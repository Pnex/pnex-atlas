// C interface of nigiri for the crate `transit`: a request in JSON, an answer in JSON.
#include <chrono>
#include <cstring>
#include <memory>
#include <mutex>

#include "boost/json/src.hpp"

#include "utl/progress_tracker.h"

#include "nigiri/common/parse_date.h"
#include "nigiri/loader/dir.h"
#include "nigiri/loader/load.h"
#include "nigiri/loader/loader_interface.h"
#include "nigiri/routing/raptor/raptor_state.h"
#include "nigiri/routing/raptor/pong.h"
#include "nigiri/routing/raptor_search.h"
#include "nigiri/rt/frun.h"
#include "nigiri/timetable.h"

using namespace nigiri;
namespace json = boost::json;
using clock_type = std::chrono::steady_clock;

namespace {
thread_local auto limit = clock_type::time_point::max();

struct handle {
  cista::wrapped<timetable> tt_;
};

char* text(json::value const& v) {
  return strdup(json::serialize(v).c_str());
}

char* error(std::string_view message) {
  return text(json::object{{"error", message}});
}

std::string str(std::string_view s) { return std::string{s}; }

std::int64_t minutes(unixtime_t const t) {
  return t.time_since_epoch().count();
}

json::object place(timetable const& tt, location_idx_t const l) {
  auto const pos = tt.locations_.coordinates_[l];
  auto const get = [&](auto const& column) {
    return str(tt.get_default_translation(column[l]));
  };
  return {{"stop", to_idx(l)},
          {"id", str(tt.locations_.ids_[l].view())},
          {"source", to_idx(tt.locations_.src_[l])},
          {"name", get(tt.locations_.names_)},
          {"track", get(tt.locations_.platform_codes_)},
          {"lat", pos.lat()},
          {"lon", pos.lng()}};
}

json::object ride(timetable const& tt, routing::journey::run_enter_exit const& x) {
  auto const lang = lang_t{};
  auto const run = rt::frun{tt, nullptr, x.r_};
  auto const from = run[x.stop_range_.from_ - run.stop_range_.from_];
  auto const to = run[x.stop_range_.to_ - 1U - run.stop_range_.from_];
  auto stops = json::array{};
  for (auto i = x.stop_range_.from_; i != x.stop_range_.to_; ++i) {
    auto const s = run[i - run.stop_range_.from_];
    auto o = place(tt, s.get_location_idx());
    if (i != x.stop_range_.from_) {
      o["arrival"] = minutes(s.time(event_type::kArr));
    }
    if (i != x.stop_range_.to_ - 1U) {
      o["departure"] = minutes(s.time(event_type::kDep));
    }
    // The last stop has no departure.
    auto const zone = s.get_tz(i == x.stop_range_.from_ ? event_type::kDep : event_type::kArr);
    // Only the name: the rest of the zone is in the memory of the Build.
    if (zone != timezone_idx_t::invalid() && holds_alternative<pair<string, void const*>>(tt.timezones_[zone])) {
      o["tz"] = str(tt.timezones_[zone].as<pair<string, void const*>>().first.view());
    }
    stops.emplace_back(std::move(o));
  }
  auto const dep = event_type::kDep;
  auto const color = from.get_route_color(dep);
  auto const& agency = from.get_provider(dep);
  return {{"mode", static_cast<unsigned>(from.get_clasz(dep))},
          {"route", str(from.route_short_name(dep, lang))},
          {"route_long", str(from.route_long_name(dep, lang))},
          {"route_id", str(from.get_route_id(dep))},
          {"trip", str(from.trip_short_name(dep, lang))},
          {"trip_id", str(run.id().id_)},
          {"headsign", str(from.direction(lang, dep))},
          {"color", to_str(color.color_).value_or("")},
          {"text_color", to_str(color.text_color_).value_or("")},
          {"agency", str(tt.get_default_translation(agency.name_))},
          {"agency_url", str(tt.get_default_translation(agency.url_))},
          {"source", to_idx(run.id().src_)},
          {"stops", std::move(stops)}};
}

std::vector<routing::offset> offsets(timetable const& tt, json::array const& list) {
  auto out = std::vector<routing::offset>{};
  for (auto const& x : list) {
    auto const l = x.at(0).to_number<unsigned>();
    if (l < tt.n_locations()) {
      out.emplace_back(location_idx_t{l}, duration_t{x.at(1).to_number<int>()}, routing::transport_mode_t{});
    }
  }
  return out;
}

json::value search(timetable const& tt, json::object const& r) {
  auto q = routing::query{};
  auto const number = [&](char const* key) { return r.at(key).to_number<std::int64_t>(); };
  auto const start_time = unixtime_t{i32_minutes{number("start")}};
  auto const end_time = unixtime_t{i32_minutes{number("end")}};
  auto const range = tt.external_interval();
  if (!range.contains(start_time)) {
    return json::object{{"error", "the timetable does not have this date"}, {"from", minutes(range.from_)}, {"to", minutes(range.to_)}};
  }
  auto const arrive_by = r.at("arrive_by").as_bool();
  auto const window = start_time != end_time;
  if (window) {
    q.start_time_ = interval<unixtime_t>{start_time, end_time};
  } else {
    q.start_time_ = start_time;
  }
  q.start_match_mode_ = q.dest_match_mode_ = routing::location_match_mode::kIntermodal;
  auto const start = offsets(tt, r.at("from").as_array());
  auto const dest = offsets(tt, r.at("to").as_array());
  // A search against the time starts at the destination.
  q.start_ = arrive_by ? dest : start;
  q.destination_ = arrive_by ? start : dest;
  q.max_transfers_ = static_cast<std::uint8_t>(number("max_transfers"));
  q.max_travel_time_ = duration_t{number("max_minutes")};
  q.min_connection_count_ = static_cast<unsigned>(number("results"));
  auto const earlier = r.at("earlier").as_bool();
  q.extend_interval_later_ = window && !earlier;
  q.extend_interval_earlier_ = window && earlier;
  q.allowed_claszes_ = static_cast<routing::clasz_mask_t>(number("modes"));

  thread_local auto s = routing::search_state{};
  thread_local auto a = routing::raptor_state{};
  auto const dir = arrive_by ? direction::kBackward : direction::kForward;
  // As MOTIS: `pong` goes from one journey to the next, `raptor` tries each departure. `pong` has one direction only.
  auto const found = window && arrive_by == earlier ? routing::pong_search(tt, nullptr, s, a, std::move(q), dir)
                                                    : routing::raptor_search(tt, nullptr, s, a, std::move(q), dir);
  auto journeys = json::array{};
  for (auto const& j : *found.journeys_) {
    auto legs = json::array{};
    for (auto const& l : j.legs_) {
      auto o = json::object{{"departure", minutes(l.dep_time_)}, {"arrival", minutes(l.arr_time_)}};
      // The special stations START and END have no place.
      if (to_idx(l.from_) >= special_stations_names.size()) {
        o["from"] = place(tt, l.from_);
      }
      if (to_idx(l.to_) >= special_stations_names.size()) {
        o["to"] = place(tt, l.to_);
      }
      if (auto const x = std::get_if<routing::journey::run_enter_exit>(&l.uses_)) {
        o["ride"] = ride(tt, *x);
      }
      legs.emplace_back(std::move(o));
    }
    journeys.emplace_back(json::object{{"departure", minutes(j.departure_time())},
                                       {"arrival", minutes(j.arrival_time())},
                                       {"transfers", j.transfers_},
                                       {"legs", std::move(legs)}});
  }
  return json::object{{"from", minutes(found.interval_.from_)}, {"to", minutes(found.interval_.to_)}, {"journeys", std::move(journeys)}};
}
}  // namespace

// nigiri calls this function between the steps of a search.
namespace ctx {
void throw_if_cancelled() {
  if (clock_type::now() > limit) {
    throw std::runtime_error{"timeout"};
  }
}
}  // namespace ctx

extern "C" char* atlas_transit_build(char const* request) {
  try {
    auto const r = json::parse(request).as_object();
    // The progress tracker of nigiri is global: one build at a time.
    static auto mutex = std::mutex{};
    auto const lock = std::lock_guard{mutex};
    auto const tracker = utl::activate_progress_tracker("timetable");
    auto const silencer = utl::global_progress_bars{true};
    auto config = loader::loader_config{};
    config.default_tz_ = r.at("time_zone").as_string();
    config.adjust_footpaths_ = true;
    auto sources = std::vector<loader::timetable_source>{};
    for (auto const& f : r.at("files").as_array()) {
      sources.push_back({.tag_ = str(f.at("tag").as_string()), .path_ = str(f.at("path").as_string()), .loader_config_ = config});
    }
    auto const start = parse_date(str(r.at("start").as_string()));
    auto options = loader::finalize_options{};
    options.merge_dupes_inter_src_ = true;
    auto tt = loader::load(sources, options, {start, start + date::days{r.at("days").to_number<int>()}}, nullptr, nullptr);
    tt.write(str(r.at("out").as_string()));
    return text(json::object{{"stops", tt.n_locations() - special_stations_names.size()}, {"trips", tt.n_trips()}});
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

extern "C" void* atlas_transit_open(char const* path, char** message) {
  try {
    // cista writes some pointers when it opens the file: only these pages become private memory.
    auto file = cista::mmap{path, cista::mmap::protection::COPY_ON_WRITE};
    auto const tt = cista::deserialize<timetable, cista::kDefaultMode>(file);
    return new handle{cista::wrapped{cista::memory_holder{cista::buf{std::move(file)}}, tt}};
  } catch (std::exception const& e) {
    *message = error(e.what());
    return nullptr;
  }
}

extern "C" void atlas_transit_close(void* h) { delete static_cast<handle*>(h); }

// The stops at `radius` metres or less.
extern "C" char* atlas_transit_near(void const* h, double lat, double lon, double radius) {
  try {
    auto const& tt = *static_cast<handle const*>(h)->tt_;
    auto out = json::array{};
    auto const margin = radius / 111000.0;
    for (auto l = location_idx_t{special_stations_names.size()}; l != tt.n_locations(); ++l) {
      auto const pos = tt.locations_.coordinates_[l];
      if (std::abs(pos.lat() - lat) > margin) {
        continue;
      }
      auto const d = geo::distance(pos, geo::latlng{lat, lon});
      if (d <= radius) {
        auto o = place(tt, l);
        o["distance"] = d;
        out.emplace_back(std::move(o));
      }
    }
    return text(out);
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

// The stop `id` of the GTFS file number `source`, or `null`.
extern "C" char* atlas_transit_stop(void const* h, unsigned source, char const* id) {
  try {
    auto const& tt = *static_cast<handle const*>(h)->tt_;
    auto const l = tt.find(location_id{id, source_idx_t{static_cast<source_idx_t::value_t>(source)}});
    return text(l.has_value() ? json::value(place(tt, *l)) : json::value(nullptr));
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

extern "C" char* atlas_transit_search(void const* h, char const* request, long long timeout_ms) {
  try {
    limit = clock_type::now() + std::chrono::milliseconds{timeout_ms};
    return text(search(*static_cast<handle const*>(h)->tt_, json::parse(request).as_object()));
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

extern "C" void atlas_transit_free(char* answer) { free(answer); }

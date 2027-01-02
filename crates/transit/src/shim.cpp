// C interface of nigiri for the crate `transit`: a request in JSON, an answer in JSON.
#include <chrono>
#include <cstring>
#include <filesystem>
#include <map>
#include <memory>
#include <mutex>
#include <set>

#include "boost/json/src.hpp"

#include "utl/progress_tracker.h"

#include "geo/constants.h"
#include "geo/polyline.h"

#include "nigiri/common/parse_date.h"
#include "nigiri/for_each_meta.h"
#include "nigiri/loader/dir.h"
#include "nigiri/loader/load.h"
#include "nigiri/loader/loader_interface.h"
#include "nigiri/routing/one_to_all.h"
#include "nigiri/routing/raptor/raptor_state.h"
#include "nigiri/routing/raptor/pong.h"
#include "nigiri/routing/raptor_search.h"
#include "nigiri/rt/frun.h"
#include "nigiri/shapes_storage.h"
#include "nigiri/timetable.h"

using namespace nigiri;
namespace json = boost::json;
using clock_type = std::chrono::steady_clock;

namespace {
thread_local auto limit = clock_type::time_point::max();

// The real lines of the vehicles. A part goes from one stop to the next. Many trips have the same parts.
struct lines {
  // In the format polyline, with 5 digits.
  vecvec<std::uint32_t, char> parts_;
  // The parts of a trip.
  vecvec<std::uint32_t, std::uint32_t> patterns_;
  vector<std::uint32_t> trips_;
};
constexpr auto const kNoLine = std::numeric_limits<std::uint32_t>::max();
constexpr auto const kLineMetres = 4.0;

struct handle {
  cista::wrapped<timetable> tt_;
  std::optional<cista::wrapped<lines>> lines_;
};

std::string encode(geo::polyline const& line) {
  auto out = std::string{};
  auto last = std::array<std::int64_t, 2>{};
  for (auto const& p : line) {
    auto const now = std::array<std::int64_t, 2>{std::llround(p.lat() * 1e5), std::llround(p.lng() * 1e5)};
    for (auto i = 0U; i != 2U; ++i) {
      auto const d = now[i] - last[i];
      auto n = static_cast<std::uint64_t>(d < 0 ? ~(d << 1) : d << 1);
      for (; n >= 0x20U; n >>= 5U) {
        out.push_back(static_cast<char>((0x20U | (n & 0x1fU)) + 63U));
      }
      out.push_back(static_cast<char>(n + 63U));
    }
    last = now;
  }
  return out;
}

lines make_lines(timetable const& tt, shapes_storage const& shapes) {
  auto out = lines{};
  auto parts = hash_map<std::string, std::uint32_t>{};
  // The trips of one line have the same shape and the same positions of the stops in it.
  auto known = std::map<std::pair<scoped_shape_idx_t, shape_offset_idx_t>, std::uint32_t>{};
  auto cuts = std::map<std::tuple<scoped_shape_idx_t, unsigned, unsigned>, std::uint32_t>{};
  auto const n = std::min<std::size_t>(tt.n_trips(), shapes.trip_offset_indices_.size());
  for (auto t = trip_idx_t{0U}; t != n; ++t) {
    auto const [shape, at] = shapes.trip_offset_indices_[t];
    if (at == shape_offset_idx_t::invalid()) {
      out.trips_.push_back(kNoLine);
      continue;
    }
    auto const [it, is_new] = known.try_emplace({shape, at}, static_cast<std::uint32_t>(out.patterns_.size()));
    out.trips_.push_back(it->second);
    if (!is_new) {
      continue;
    }
    auto const points = shapes.get_shape(shape);
    auto const offsets = shapes.offsets_[at];
    auto pattern = std::vector<std::uint32_t>{};
    for (auto i = 1U; i < offsets.size(); ++i) {
      auto const from = to_idx(offsets[i - 1U]);
      auto const to = to_idx(offsets[i]);
      if (from > to || to >= points.size()) {
        pattern.push_back(kNoLine);
        continue;
      }
      auto const [cut, is_new_cut] = cuts.try_emplace({shape, from, to}, kNoLine);
      if (is_new_cut) {
        auto const part = points.subspan(from, to - from + 1U);
        auto const text = encode(geo::simplify(geo::polyline(part.begin(), part.end()), kLineMetres / geo::kEarthRadiusMeters));
        auto const [p, is_new_part] = parts.try_emplace(text, static_cast<std::uint32_t>(out.parts_.size()));
        if (is_new_part) {
          out.parts_.emplace_back(text);
        }
        cut->second = p->second;
      }
      pattern.push_back(cut->second);
    }
    out.patterns_.emplace_back(pattern);
  }
  return out;
}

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

// The place of a stop of a run, with its times.
json::object stop_time(timetable const& tt, rt::run_stop const s) {
  auto o = place(tt, s.get_location_idx());
  auto const first = s.stop_idx_ == 0U;
  if (!first) {
    o["arrival"] = minutes(s.time(event_type::kArr));
  }
  if (s.stop_idx_ != s.fr_->size() - 1U) {
    o["departure"] = minutes(s.time(event_type::kDep));
  }
  // The last stop has no departure.
  auto const zone = s.get_tz(first ? event_type::kDep : event_type::kArr);
  // Only the name: the rest of the zone is in the memory of the Build.
  if (zone != timezone_idx_t::invalid() && holds_alternative<pair<string, void const*>>(tt.timezones_[zone])) {
    o["tz"] = str(tt.timezones_[zone].as<pair<string, void const*>>().first.view());
  }
  return o;
}

// The day and the time of the first stop of a trip, in the GTFS file: `20270105_08:00`.
std::string trip_start(rt::run_stop const s, event_type const ev) {
  auto const [day, time] = s.get_trip_start(ev);
  return fmt::format("{}_{:02}:{:02}", date::format("%Y%m%d", day), time.count() / 60, time.count() % 60);
}

// The line and the trip of the vehicle at a stop.
json::object vehicle(timetable const& tt, rt::run_stop const s, event_type const ev) {
  auto const lang = lang_t{};
  auto const color = s.get_route_color(ev);
  auto const& agency = s.get_provider(ev);
  auto const trip = s.get_trip_idx(ev);
  auto const type = s.route_type(ev);
  return {{"mode", static_cast<unsigned>(s.get_clasz(ev))},
          {"route", str(s.route_short_name(ev, lang))},
          {"route_long", str(s.route_long_name(ev, lang))},
          {"route_id", str(s.get_route_id(ev))},
          {"route_type", type.has_value() ? json::value(to_idx(*type)) : json::value(nullptr)},
          {"direction", s.get_direction_id(ev) == 0 ? "0" : "1"},
          {"trip", str(s.trip_short_name(ev, lang))},
          {"trip_id", str(tt.trip_id_strings_[trip].view())},
          {"trip_start", trip_start(s, ev)},
          {"display", str(s.display_name(ev, lang))},
          {"headsign", str(s.direction(lang, ev))},
          {"color", to_str(color.color_).value_or("")},
          {"text_color", to_str(color.text_color_).value_or("")},
          {"agency_id", str(tt.strings_.try_get(agency.id_).value_or(""))},
          {"agency", str(tt.get_default_translation(agency.name_))},
          {"agency_url", str(tt.get_default_translation(agency.url_))},
          {"source", to_idx(tt.trip_id_src_[trip])}};
}

// `lines` can be null. The stop where a part starts has this part.
json::object ride(timetable const& tt, lines const* real, routing::journey::run_enter_exit const& x) {
  auto const run = rt::frun{tt, nullptr, x.r_};
  auto stops = json::array{};
  for (auto i = x.stop_range_.from_; i != x.stop_range_.to_; ++i) {
    auto o = stop_time(tt, run[i - run.stop_range_.from_]);
    if (i == x.stop_range_.from_) {
      o.erase("arrival");
    }
    if (i == x.stop_range_.to_ - 1U) {
      o.erase("departure");
    }
    stops.emplace_back(std::move(o));
  }
  if (real != nullptr) {
    run.for_each_trip([&](trip_idx_t const t, interval<stop_idx_t> const range) {
      if (to_idx(t) >= real->trips_.size() || real->trips_[to_idx(t)] == kNoLine) {
        return;
      }
      auto const pattern = real->patterns_[real->trips_[to_idx(t)]];
      auto const last = std::min<unsigned>(range.to_, x.stop_range_.to_);
      for (auto i = std::max<unsigned>(range.from_, x.stop_range_.from_); i + 1U < last; ++i) {
        auto const part = i - range.from_;
        if (part < pattern.size() && pattern[part] != kNoLine) {
          stops[i - x.stop_range_.from_].as_object()["line"] = str(real->parts_[pattern[part]].view());
        }
      }
    });
  }
  auto out = vehicle(tt, run[x.stop_range_.from_ - run.stop_range_.from_], event_type::kDep);
  out["stops"] = std::move(stops);
  return out;
}

// The trip with this id and this start (`trip_start`), from its first stop to its last one, or `null`.
json::value trip(timetable const& tt, lines const* real, source_idx_t const source, std::string_view id, std::string_view start) {
  auto const key = [&](trip_idx_t const t) { return std::pair{tt.trip_id_src_[t], tt.trip_id_strings_[t].view()}; };
  auto const wanted = std::pair{source, id};
  // The caller checks that the day has 8 digits.
  auto const day = parse_date(fmt::format("{}-{}-{}", start.substr(0, 4), start.substr(4, 2), start.substr(6, 2)));
  auto it = std::lower_bound(begin(tt.trip_id_to_idx_), end(tt.trip_id_to_idx_), wanted, [&](trip_idx_t const t, auto const& w) { return key(t) < w; });
  for (; it != end(tt.trip_id_to_idx_) && key(*it) == wanted; ++it) {
    for (auto const& [transport, stops] : tt.trip_transport_ranges_[*it]) {
      auto const& days = tt.bitfields_[tt.transport_traffic_days_[transport]];
      // The day in UTC can be the day before or after the day of the GTFS file. A trip can start after 24:00.
      for (auto d = -3; d <= 3; ++d) {
        auto const n = (day + date::days{d} - tt.internal_interval_days().from_).count();
        if (n < 0 || n >= kMaxDays || !days.test(static_cast<std::size_t>(n))) {
          continue;
        }
        auto const size = static_cast<stop_idx_t>(tt.route_location_seq_[tt.transport_route_[transport]].size());
        auto const run = rt::run{.t_ = {transport, day_idx_t{n}}, .stop_range_ = {stop_idx_t{0U}, size}};
        auto const full = rt::frun{tt, nullptr, run};
        if (trip_start(full[stops.from_], event_type::kDep) == start) {
          return ride(tt, real, routing::journey::run_enter_exit{run, stop_idx_t{0U}, static_cast<stop_idx_t>(size - 1U)});
        }
      }
    }
  }
  return nullptr;
}

// A stop with the other stops of its station, and those with the same name.
std::set<location_idx_t> station(timetable const& tt, location_idx_t const l) {
  auto out = std::set<location_idx_t>{l};
  routing::for_each_meta(tt, nullptr, routing::location_match_mode::kEquivalent, tt.locations_.get_root_idx(l), [&](location_idx_t const p) { out.insert(p); });
  return out;
}

// The departures or the arrivals at some stops and at the stops with the same station or the same name. `at` is the first
// minute, or the last one with `earlier`. The list has all the events of `window` minutes, or more to have `count` events.
json::value stop_times(timetable const& tt, json::object const& r) {
  auto const number = [&](char const* key) { return r.at(key).to_number<std::int64_t>(); };
  auto const at = number("at");
  auto const count = static_cast<std::size_t>(number("count"));
  auto const max = static_cast<std::size_t>(number("max"));
  auto const window = number("window");
  auto const earlier = r.at("earlier").as_bool();
  auto const ev = r.at("arrive_by").as_bool() ? event_type::kArr : event_type::kDep;
  auto const modes = static_cast<routing::clasz_mask_t>(number("modes"));
  auto const base = minutes(unixtime_t{tt.internal_interval_days().from_});
  auto const range = tt.external_interval();
  if (!range.contains(unixtime_t{i32_minutes{at}})) {
    return json::object{{"error", "the timetable does not have this date"}};
  }

  auto places = std::set<location_idx_t>{};
  for (auto const& x : r.at("stops").as_array()) {
    auto const l = location_idx_t{x.to_number<unsigned>()};
    if (l >= tt.n_locations()) {
      continue;
    }
    if (r.at("exact").as_bool()) {
      places.insert(l);
    } else {
      places.merge(station(tt, l));
    }
  }
  // nigiri can make several stops of one stop.
  for (auto const l : std::vector<location_idx_t>(begin(places), end(places))) {
    tt.locations_.for_each_virt(l, [&](location_idx_t const v) { places.insert(v); });
  }

  struct event {
    std::int64_t time_;
    trip_idx_t trip_;
    transport t_;
    stop_idx_t stop_;
  };
  // From the nearest event to `at`.
  auto const less = [&](event const& a, event const& b) {
    return std::tuple{earlier ? -a.time_ : a.time_, a.trip_} < std::tuple{earlier ? -b.time_ : b.time_, b.trip_};
  };
  auto events = std::vector<event>{};
  auto const day = std::int64_t{1440};
  auto const last = earlier ? at - minutes(range.from_) : minutes(range.to_) - at;
  // A small range first: a large station has many events in one day.
  for (auto size = std::max(window, std::int64_t{60});; size *= 4) {
    events.clear();
    auto const from = (earlier ? at - size : at) - base;
    auto const to = (earlier ? at : at + size) - base;
    for (auto const l : places) {
      for (auto const route : tt.location_routes_[l]) {
        if (!routing::is_allowed(modes, tt.route_clasz_[route])) {
          continue;
        }
        auto const seq = tt.route_location_seq_[route];
        for (auto i = stop_idx_t{0U}; i != seq.size(); ++i) {
          auto const s = stop{seq[i]};
          if (s.location_idx() != l || (ev == event_type::kDep ? i == seq.size() - 1U || !s.in_allowed() : i == 0U || !s.out_allowed())) {
            continue;
          }
          for (auto const t : tt.route_transport_ranges_[route]) {
            auto const time = static_cast<std::int64_t>(tt.event_mam(t, i, ev).as_duration().count());
            auto const& days = tt.bitfields_[tt.transport_traffic_days_[t]];
            auto const first = std::max(std::int64_t{0}, (from - time + day - 1) / day);
            for (auto d = first; d < kMaxDays && time + d * day <= to; ++d) {
              if (time + d * day >= from && days.test(static_cast<std::size_t>(d))) {
                auto const run = rt::frun{tt, nullptr, {.t_ = {t, day_idx_t{d}}, .stop_range_ = {i, static_cast<stop_idx_t>(i + 1U)}}};
                events.push_back({base + time + d * day, run[0].get_trip_idx(ev), run.t_, i});
              }
            }
          }
        }
      }
    }
    if (events.size() >= count || size >= last) {
      break;
    }
  }
  std::sort(begin(events), end(events), less);
  // A trip that comes two times in the data.
  events.erase(std::unique(begin(events), end(events), [](event const& a, event const& b) { return a.time_ == b.time_ && a.trip_ == b.trip_; }), end(events));
  // The events of one minute stay together: the next page starts one minute later.
  auto n = std::size_t{0U};
  while (n != events.size() && (n < count || std::abs(events[n].time_ - at) <= window || (n != 0U && events[n].time_ == events[n - 1U].time_))) {
    ++n;
  }
  if (n > max) {
    return json::object{{"error", "too many stop times"}};
  }
  events.resize(n);
  auto out = json::array{};
  for (auto const& e : events) {
    auto const run = rt::frun{tt, nullptr, {.t_ = e.t_, .stop_range_ = {e.stop_, static_cast<stop_idx_t>(e.stop_ + 1U)}}};
    auto const s = run[0];
    auto o = vehicle(tt, s, ev);
    o["time"] = e.time_;
    o["place"] = stop_time(tt, s);
    o["first"] = stop_time(tt, s.get_first_trip_stop(ev));
    o["last"] = stop_time(tt, s.get_last_trip_stop(ev));
    o["bikes"] = s.is_flag_set(kBikesAllowed, ev);
    o["wheelchair"] = s.is_flag_set(kWheelchairAccessible, ev);
    o["reservation"] = !s.is_flag_set(kReservationNotRequired, ev);
    out.emplace_back(std::move(o));
  }
  return out;
}

// `[stop, minutes]`, or `[stop, minutes, true]` for all the stops of the station.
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

// A station also has the paths from the other stations near it.
routing::location_match_mode match_mode(json::array const& list) {
  auto const is_station = !list.empty() && list[0].as_array().size() > 2U && list[0].at(2).as_bool();
  return is_station ? routing::location_match_mode::kEquivalent : routing::location_match_mode::kIntermodal;
}

json::value search(timetable const& tt, lines const* real, json::object const& r) {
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
  auto const start = offsets(tt, r.at("from").as_array());
  auto const dest = offsets(tt, r.at("to").as_array());
  // A search against the time starts at the destination.
  q.start_ = arrive_by ? dest : start;
  q.destination_ = arrive_by ? start : dest;
  q.start_match_mode_ = match_mode(r.at(arrive_by ? "to" : "from").as_array());
  q.dest_match_mode_ = match_mode(r.at(arrive_by ? "from" : "to").as_array());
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
        o["ride"] = ride(tt, real, *x);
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
// The stops with a vehicle in a box. A stop with several platforms comes one time with `grouped`.
json::value box(timetable const& tt, json::object const& r) {
  auto const number = [&](char const* key) { return r.at(key).to_number<double>(); };
  auto const south = number("south"), north = number("north"), west = number("west"), east = number("east");
  auto const max = r.at("max").to_number<std::size_t>();
  auto const modes = r.at("modes").to_number<routing::clasz_mask_t>();
  auto const grouped = r.at("grouped").as_bool();
  // By stop: its modes. nigiri can make several stops of one stop.
  auto found = std::map<std::pair<source_idx_t, std::string_view>, std::pair<location_idx_t, unsigned>>{};
  for (auto l = location_idx_t{special_stations_names.size()}; l != tt.n_locations(); ++l) {
    auto const pos = tt.locations_.coordinates_[l];
    if (pos.lat() < south || pos.lat() > north || pos.lng() < west || pos.lng() > east) {
      continue;
    }
    auto mask = 0U;
    for (auto const route : tt.location_routes_[l]) {
      mask |= 1U << static_cast<unsigned>(tt.route_clasz_[route]);
    }
    if ((mask & modes) == 0U) {
      continue;
    }
    auto const shown = grouped ? tt.locations_.get_root_idx(l) : l;
    auto const [it, is_new] = found.try_emplace({tt.locations_.src_[shown], tt.locations_.ids_[shown].view()}, shown, 0U);
    it->second.second |= mask;
    if (found.size() > max) {
      return json::object{{"error", "too many stops"}};
    }
  }
  auto out = json::array{};
  for (auto const& [_, x] : found) {
    auto o = place(tt, x.first);
    o["modes"] = x.second;
    out.emplace_back(std::move(o));
  }
  return out;
}

// The stops that a person reaches from some stops at a time, or from which the person arrives at this time.
json::value reach(timetable const& tt, json::object const& r) {
  auto const number = [&](char const* key) { return r.at(key).to_number<std::int64_t>(); };
  auto const start = unixtime_t{i32_minutes{number("at")}};
  if (!tt.external_interval().contains(start)) {
    return json::object{{"error", "the timetable does not have this date"}};
  }
  auto const back = r.at("arrive_by").as_bool();
  auto const transfers = static_cast<std::uint8_t>(number("max_transfers"));
  auto q = routing::query{};
  q.start_time_ = start;
  q.start_ = offsets(tt, r.at("from").as_array());
  q.start_match_mode_ = match_mode(r.at("from").as_array());
  q.max_transfers_ = transfers;
  q.max_travel_time_ = duration_t{number("max_minutes")};
  q.allowed_claszes_ = static_cast<routing::clasz_mask_t>(number("modes"));
  auto const state = back ? routing::one_to_all<direction::kBackward>(tt, nullptr, std::move(q)) : routing::one_to_all<direction::kForward>(tt, nullptr, std::move(q));
  struct best {
    location_idx_t stop_;
    int minutes_;
    unsigned k_;
  };
  auto found = std::map<std::pair<source_idx_t, std::string_view>, best>{};
  for (auto l = location_idx_t{special_stations_names.size()}; l != tt.n_locations(); ++l) {
    auto const x = routing::get_fastest_one_to_all_offsets(tt, state, back ? direction::kBackward : direction::kForward, l, start, transfers);
    if (x.k_ == std::numeric_limits<std::uint8_t>::max()) {
      continue;
    }
    auto const now = best{l, std::abs(static_cast<int>(x.duration_)), x.k_};
    auto const [it, is_new] = found.try_emplace({tt.locations_.src_[l], tt.locations_.ids_[l].view()}, now);
    if (!is_new && now.minutes_ < it->second.minutes_) {
      it->second = now;
    }
  }
  auto out = json::array{};
  for (auto const& [_, x] : found) {
    out.emplace_back(json::object{{"place", place(tt, x.stop_)}, {"duration", x.minutes_}, {"k", x.k_}});
  }
  return out;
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
    // nigiri writes the points of the GTFS files in some large files, and they are not necessary after the Build.
    auto const folder = std::filesystem::path{str(r.at("lines").as_string()) + ".tmp"};
    std::filesystem::remove_all(folder);
    auto shapes = std::make_unique<shapes_storage>(folder, cista::mmap::protection::WRITE);
    auto tt = loader::load(sources, options, {start, start + date::days{r.at("days").to_number<int>()}}, nullptr, shapes.get());
    auto const real = make_lines(tt, *shapes);
    shapes.reset();
    std::filesystem::remove_all(folder);
    cista::write(str(r.at("lines").as_string()), real);
    tt.write(str(r.at("out").as_string()));
    // The trips with one day or more in the timetable, for each file.
    auto active = std::vector<std::uint64_t>(sources.size());
    for (auto const t : tt.trip_id_to_idx_) {
      for (auto const& [transport, stops] : tt.trip_transport_ranges_[t]) {
        if (tt.bitfields_[tt.transport_traffic_days_[transport]].any()) {
          ++active[to_idx(tt.trip_id_src_[t])];
          break;
        }
      }
    }
    return text(json::object{{"stops", tt.n_locations() - special_stations_names.size()}, {"trips", tt.n_trips()}, {"active", json::value_from(active)}});
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

// `lines` can be null: a line from stop to stop.
extern "C" void* atlas_transit_open(char const* path, char const* lines_path, char** message) {
  try {
    // cista writes some pointers when it opens the file: only these pages become private memory.
    auto file = cista::mmap{path, cista::mmap::protection::COPY_ON_WRITE};
    auto const tt = cista::deserialize<timetable, cista::kDefaultMode>(file);
    auto out = std::make_unique<handle>(cista::wrapped{cista::memory_holder{cista::buf{std::move(file)}}, tt}, std::nullopt);
    if (lines_path != nullptr) {
      auto real = cista::mmap{lines_path, cista::mmap::protection::COPY_ON_WRITE};
      auto const l = cista::deserialize<lines, cista::kDefaultMode>(real);
      out->lines_.emplace(cista::memory_holder{cista::buf{std::move(real)}}, l);
    }
    return out.release();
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

extern "C" char* atlas_transit_trip(void const* h, unsigned source, char const* id, char const* start) {
  try {
    auto const& x = *static_cast<handle const*>(h);
    return text(trip(*x.tt_, x.lines_.has_value() ? x.lines_->get() : nullptr, source_idx_t{static_cast<source_idx_t::value_t>(source)}, id, start));
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

extern "C" char* atlas_transit_stop_times(void const* h, char const* request) {
  try {
    return text(stop_times(*static_cast<handle const*>(h)->tt_, json::parse(request).as_object()));
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

extern "C" char* atlas_transit_search(void const* h, char const* request, long long timeout_ms) {
  try {
    limit = clock_type::now() + std::chrono::milliseconds{timeout_ms};
    auto const& x = *static_cast<handle const*>(h);
    return text(search(*x.tt_, x.lines_.has_value() ? x.lines_->get() : nullptr, json::parse(request).as_object()));
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

extern "C" char* atlas_transit_box(void const* h, char const* request) {
  try {
    return text(box(*static_cast<handle const*>(h)->tt_, json::parse(request).as_object()));
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

extern "C" char* atlas_transit_reach(void const* h, char const* request) {
  try {
    // shortcut: no time limit; the largest travel time limits the search.
    limit = clock_type::time_point::max();
    return text(reach(*static_cast<handle const*>(h)->tt_, json::parse(request).as_object()));
  } catch (std::exception const& e) {
    return error(e.what());
  }
}

extern "C" void atlas_transit_free(char* answer) { free(answer); }

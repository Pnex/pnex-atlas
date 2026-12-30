#include "nigiri/loader/register.h"

#include <cassert>

#include "geo/latlng.h"

#include "nigiri/loader/gtfs/route.h"
#include "nigiri/loader/gtfs/tz_map.h"
#include "nigiri/loader/import_context.h"


#include "nigiri/timetable.h"
#include "nigiri/types.h"

#include "utl/get_or_create.h"

namespace nigiri::loader {

gtfs::tz_map dummy_tz_map;

// ==========
// Attributes
// ----------

attribute::attribute(timetable* tt,
                     std::string_view code,
                     translation_idx_t text)
    : code_{code, generic_string::non_owning}, text_{text}, tt_{tt} {}

std::string_view attribute::get_code() const { return code_; }
void attribute::set_code(std::string_view s) { code_.set_owning(s); }

std::string_view attribute::get_text() const {
  return tt_->get_default_translation(text_);
}
translated_str_t attribute::get_text_translations() const {
  return tt_->get(text_);
}
void attribute::set_text(translated_str_t t) {
  text_ = tt_->register_translation(t);
}

// =======
// Agency
// -------

agency::agency(timetable& tt,
               source_idx_t const src,
               std::string_view id,
               translation_idx_t name,
               translation_idx_t url,
               translation_idx_t fare_url,
               timezone_idx_t const tz_idx,
               gtfs::tz_map& tz_map)
    : src_{src},
      id_{id},
      name_{std::move(name)},
      url_{std::move(url)},
      fare_url_{std::move(fare_url)},
      timezone_idx_{tz_idx},
      tt_{&tt},
      tz_map_{&tz_map} {}

agency::agency(timetable& tt, provider_idx_t const a)
    : id_{tt.strings_.get(tt.providers_[a].id_)},
      name_{tt.providers_[a].name_},
      url_{tt.providers_[a].url_},
      timezone_idx_{tt.providers_[a].tz_},
      tt_{&tt} {}

std::string_view agency::get_id() const { return id_; }

std::string_view agency::get_name() const {
  return tt_->get_default_translation(name_);
}
translated_str_t agency::get_name_translations() const {
  return tt_->get(name_);
}
void agency::set_name(translated_str_t x) {
  name_ = tt_->register_translation(x);
}

std::string_view agency::get_url() const {
  return tt_->get_default_translation(url_);
}
translated_str_t agency::get_url_translations() const { return tt_->get(url_); }
void agency::set_url(translated_str_t x) {
  url_ = tt_->register_translation(x);
}

std::string_view agency::get_fare_url() const {
  return tt_->get_default_translation(fare_url_);
}
translated_str_t agency::get_fare_url_translations() const {
  return tt_->get(fare_url_);
}
void agency::set_fare_url(translated_str_t x) {
  url_ = tt_->register_translation(x);
}

std::optional<std::string_view> agency::get_timezone() const {
  return gtfs::get_timezone_name(*tt_, timezone_idx_);
}
void agency::set_timezone(std::string_view x) {
  timezone_idx_ = gtfs::get_tz_idx(*tt_, *tz_map_, x);
}

// ========
// Location
// --------

location::location(timetable const& tt, location_idx_t const l)
    : src_{tt.locations_.src_[l]},
      id_{tt.locations_.ids_[l].view()},
      name_{tt.locations_.names_[l]},
      platform_code_{tt.locations_.platform_codes_[l]},
      stop_code_{tt.locations_.stop_codes_[l]},
      description_{tt.locations_.descriptions_[l]},
      pos_{tt.locations_.coordinates_[l]},
      type_{tt.locations_.types_[l]},
      parent_{tt.locations_.parents_[l]},
      timezone_idx_{tt.locations_.location_timezones_[l]},
      transfer_time_{tt.locations_.transfer_time_[l]},
      tt_{const_cast<timetable*>(&tt)} {}

location::location(timetable& tt,
                   source_idx_t src,
                   std::string_view id,
                   translation_idx_t name,
                   translation_idx_t platform_code,
                   translation_idx_t stop_code,
                   translation_idx_t desc,
                   geo::latlng pos,
                   location_type type,
                   location_idx_t parent,
                   timezone_idx_t timezone,
                   duration_t transfer_time,
                   gtfs::tz_map& tz_map)
    : src_{src},
      id_{id},
      name_{name},
      platform_code_{platform_code},
      stop_code_{stop_code},
      description_{desc},
      pos_{pos},
      type_{type},
      parent_{parent},
      timezone_idx_{timezone},
      transfer_time_{transfer_time},
      tt_{&tt},
      tz_map_{&tz_map} {}

std::string_view location::get_id() const { return id_; }

std::string_view location::get_name() const {
  return tt_->get_default_translation(name_);
}
translated_str_t location::get_name_translations() const {
  return tt_->get(name_);
}
void location::set_name(translated_str_t x) {
  name_ = tt_->register_translation(x);
}

std::string_view location::get_platform_code() const {
  return tt_->get_default_translation(platform_code_);
}
translated_str_t location::get_platform_code_translations() const {
  return tt_->get(platform_code_);
}
void location::set_platform_code(translated_str_t x) {
  platform_code_ = tt_->register_translation(x);
}

std::string_view location::get_stop_code() const {
  return tt_->get_default_translation(stop_code_);
}
translated_str_t location::get_stop_code_translations() const {
  return tt_->get(stop_code_);
}
void location::set_stop_code(translated_str_t x) {
  stop_code_ = tt_->register_translation(x);
}

std::string_view location::get_description() const {
  return tt_->get_default_translation(description_);
}
translated_str_t location::get_description_translations() const {
  return tt_->get(description_);
}
void location::set_description(translated_str_t x) {
  description_ = tt_->register_translation(x);
}

geo::latlng location::get_pos() const { return pos_; }
void location::set_pos(geo::latlng x) { pos_ = x; }

std::optional<std::string_view> location::get_timezone() const {
  return gtfs::get_timezone_name(*tt_, timezone_idx_);
}
void location::set_timezone(std::string_view tz_name) {
  assert(tz_map_ != nullptr);
  timezone_idx_ = gtfs::get_tz_idx(*tt_, *tz_map_, tz_name);
}

duration_t::rep location::get_transfer_time() const {
  return transfer_time_.count();
}
void location::set_transfer_time(duration_t::rep const x) {
  transfer_time_ = duration_t{x};
}

// =====
// Route
// -----

route::route(timetable& tt,
             source_idx_t const src,
             std::string_view id,
             translation_idx_t short_name,
             translation_idx_t long_name,
             translation_idx_t url,
             route_type_t const route_type,
             route_color const color,
             provider_idx_t const agency,
             category_idx_t const category,
             ticketing_link_idx_t const ticketing_link)
    : src_{src},
      id_{id},
      short_name_{short_name},
      long_name_{long_name},
      url_{url},
      route_type_{route_type},
      color_{color},
      agency_{agency},
      category_{category},
      ticketing_link_(ticketing_link),
      tt_{&tt} {}

route::route(timetable& tt, source_idx_t const src, route_id_idx_t const r)
    : src_{src},
      id_{tt.route_ids_[src].ids_.get(r)},
      short_name_{tt.route_ids_[src].route_id_short_names_[r]},
      long_name_{tt.route_ids_[src].route_id_long_names_[r]},
      route_type_{tt.route_ids_[src].route_id_type_[r]},
      color_{tt.route_ids_[src].route_id_colors_[r]},
      agency_{tt.route_ids_[src].route_id_provider_[r]},
      category_{tt.route_ids_[src].route_id_category_[r]},
      tt_{&tt} {}

std::string_view route::get_id() const { return id_; }

std::string_view route::get_short_name() const {
  return tt_->get_default_translation(short_name_);
}
std::vector<translation> route::get_short_name_translations() const {
  return std::get<std::vector<translation>>(tt_->get(short_name_));
}
void route::set_short_name(translated_str_t x) {
  short_name_ = tt_->register_translation(x);
}

std::string_view route::get_long_name() const {
  return tt_->get_default_translation(long_name_);
}
translated_str_t route::get_long_name_translations() const {
  return tt_->get(long_name_);
}
void route::set_long_name(translated_str_t x) {
  long_name_ = tt_->register_translation(x);
}

std::string_view route::get_url() const {
  return tt_->get_default_translation(url_);
}
translated_str_t route::get_url_translations() const { return tt_->get(url_); }
void route::set_url(translated_str_t x) {
  long_name_ = tt_->register_translation(x);
}

route_type_t::value_t route::get_route_type() const {
  return static_cast<route_type_t::value_t>(route_type_);
}
void route::set_route_type(route_type_t::value_t x) {
  route_type_ = route_type_t{x};
}

std::uint32_t route::get_color() const { return to_idx(color_.color_); }
void route::set_color(std::uint32_t const x) { color_.color_ = color_t{x}; }

std::uint32_t route::get_text_color() const {
  return to_idx(color_.text_color_);
}
void route::set_text_color(std::uint32_t const x) {
  color_.text_color_ = color_t{x};
}

clasz route::get_clasz() const { return gtfs::to_clasz(to_idx(route_type_)); }
void route::set_clasz(clasz const x) {
  switch (x) {
    case clasz::kAir: route_type_ = route_type_t{1100}; return;
    case clasz::kHighSpeed: route_type_ = route_type_t{101}; return;
    case clasz::kLongDistance: route_type_ = route_type_t{102}; return;
    case clasz::kCoach: route_type_ = route_type_t{200}; return;
    case clasz::kNight: route_type_ = route_type_t{105}; return;
    case clasz::kRideSharing: route_type_ = route_type_t{1551}; return;
    case clasz::kRegional: route_type_ = route_type_t{103}; return;
    case clasz::kSuburban: route_type_ = route_type_t{109}; return;
    case clasz::kSubway: route_type_ = route_type_t{402}; return;
    case clasz::kTram: route_type_ = route_type_t{900}; return;
    case clasz::kBus: route_type_ = route_type_t{700}; return;
    case clasz::kShip: route_type_ = route_type_t{1000}; return;
    case clasz::kODM: route_type_ = route_type_t{1500}; return;
    case clasz::kFunicular: route_type_ = route_type_t{1400}; return;
    case clasz::kAerialLift: route_type_ = route_type_t{1300}; return;
    case clasz::kOther:
    default: route_type_ = route_type_t{1700}; return;
  }
}

agency route::get_agency() const { return agency{*tt_, agency_}; }

// ====
// Trip
// ----

trip::trip(timetable& tt,
           source_idx_t src,
           std::string_view id,
           translation_idx_t headsign,
           translation_idx_t short_name,
           translation_idx_t display_name,
           std::string_view vehicle_type_name,
           std::string_view vehicle_type_short_name,
           direction_id_t direction,
           route_id_idx_t route,
           std::array<bool, kNumRouteFlags>& flags,
           trip_debug dbg)
    : src_{src},
      id_{id},
      headsign_{headsign},
      short_name_{short_name},
      display_name_{display_name},
      vehicle_type_name_{vehicle_type_name},
      vehicle_type_short_name_{vehicle_type_short_name},
      direction_{direction},
      route_{route},
      flags_{flags},
      dbg_{dbg},
      tt_{&tt} {}

std::string_view trip::get_id() const { return id_; }

std::string_view trip::get_headsign() const {
  return tt_->get_default_translation(headsign_);
}
translated_str_t trip::get_headsign_translations() const {
  return tt_->get(headsign_);
}
void trip::set_headsign(translated_str_t x) {
  headsign_ = tt_->register_translation(x);
}

std::string_view trip::get_short_name() const {
  return tt_->get_default_translation(short_name_);
}
translated_str_t trip::get_short_name_translations() const {
  return tt_->get(short_name_);
}
void trip::set_short_name(translated_str_t x) {
  short_name_ = tt_->register_translation(x);
}

std::string_view trip::get_vehicle_type_name() const {
  return vehicle_type_name_;
}

std::string_view trip::get_vehicle_type_short_name() const {
  return vehicle_type_short_name_;
}

std::string_view trip::get_display_name() const {
  return tt_->get_default_translation(display_name_);
}
translated_str_t trip::get_display_name_translations() const {
  return tt_->get(display_name_);
}
void trip::set_display_name(translated_str_t x) {
  display_name_ = tt_->register_translation(x);
}

route trip::get_route() const { return route{*tt_, src_, route_}; }

bool trip::get_bikes_allowed() const { return flags_[kBikesAllowed]; }
void trip::set_bikes_allowed(bool const allowed) const {
  flags_[kBikesAllowed] = allowed;
}
bool trip::get_cars_allowed() const { return flags_[kCarsAllowed]; }
void trip::set_cars_allowed(bool const allowed) const {
  flags_[kCarsAllowed] = allowed;
}
bool trip::get_wheelchair_accessible() const {
  return flags_[kWheelchairAccessible];
}
void trip::set_wheelchair_accessible(bool const accessible) const {
  flags_[kWheelchairAccessible] = accessible;
}
bool trip::get_compulsory_reservation() const {
  return !flags_[kReservationNotRequired];
}
void trip::set_compulsory_reservation(bool const compulsory) const {
  flags_[kReservationNotRequired] = !compulsory;
}

// PNeX Atlas: no Lua, thus no user script.
struct script_runner::impl {};
script_runner::script_runner() = default;
script_runner::script_runner(std::string const&) {}
script_runner::~script_runner() = default;
bool process_attribute(script_runner const&, attribute&) { return true; }
bool process_location(script_runner const&, location&) { return true; }
bool process_agency(script_runner const&, agency&) { return true; }
bool process_route(script_runner const&, route&) { return true; }
bool process_trip(script_runner const&, trip&) { return true; }

attribute_idx_t register_attribute(timetable& tt, attribute const& a) {
  auto const idx = tt.attributes_.size();
  tt.attributes_.push_back(
      nigiri::attribute{.code_ = a.get_code(), .text_ = a.text_});
  return attribute_idx_t{idx};
}

provider_idx_t register_agency(timetable& tt, agency const& a) {
  auto const idx = tt.providers_.size();
  tt.providers_.emplace_back(provider{tt.strings_.store(a.id_), a.name_, a.url_,
                                      a.fare_url_, a.timezone_idx_,
                                      ticketing_link_idx_t::invalid(), a.src_});
  tt.provider_id_to_idx_.emplace_back(idx);
  return provider_idx_t{idx};
}

location_idx_t register_location(timetable& tt,
                                 import_context& ctx,
                                 location const& l) {
  auto& loc = tt.locations_;

  auto const next_idx = static_cast<location_idx_t::value_t>(loc.names_.size());
  auto const l_idx = location_idx_t{next_idx};

  if (!l.id_.empty()) {
    auto const [it, is_new] = loc.location_id_to_idx_.emplace(
        owning_location_id{.id_ = l.id_, .src_ = l.src_}, l_idx);
    if (!is_new) {
      assert(false && "duplicate station");
      log(log_lvl::error, "timetable.register_location", "duplicate station {}",
          l.id_);
      return it->second;
    }
  }

  utl::verify(next_idx <= footpath::kMaxTarget, "MAX={} locations reached",
              footpath::kMaxTarget);

  loc.names_.push_back(l.name_);
  loc.platform_codes_.push_back(l.platform_code_);
  loc.stop_codes_.push_back(l.stop_code_);
  loc.descriptions_.push_back(l.description_);
  loc.coordinates_.push_back(l.pos_);
  loc.ids_.emplace_back(l.id_);
  loc.src_.push_back(l.src_);
  loc.types_.push_back(l.type_);
  loc.location_timezones_.push_back(l.timezone_idx_);
  ctx.equivalences_.emplace_back();
  ctx.children_.emplace_back();
  loc.transfer_time_.push_back(to_transfer_time(l.transfer_time_));
  loc.parents_.push_back(l.parent_);

  assert(loc.names_.size() == next_idx + 1);
  assert(loc.platform_codes_.size() == next_idx + 1);
  assert(loc.stop_codes_.size() == next_idx + 1);
  assert(loc.descriptions_.size() == next_idx + 1);
  assert(loc.coordinates_.size() == next_idx + 1);
  assert(loc.ids_.size() == next_idx + 1);
  assert(loc.src_.size() == next_idx + 1);
  assert(loc.types_.size() == next_idx + 1);
  assert(loc.location_timezones_.size() == next_idx + 1);
  assert(ctx.equivalences_.size() == next_idx + 1);
  assert(ctx.children_.size() == next_idx + 1);
  assert(loc.transfer_time_.size() == next_idx + 1);
  assert(loc.parents_.size() == next_idx + 1);

  return l_idx;
}

paged_vecvec<route_id_idx_t, trip_idx_t>& route_id_trips(
    import_context& ctx, source_idx_t const src) {
  if (ctx.route_id_trips_.size() <= to_idx(src)) {
    ctx.route_id_trips_.resize(to_idx(src) + 1U);
  }
  return ctx.route_id_trips_[src];
}

route_id_idx_t register_route(timetable& tt,
                              import_context& ctx,
                              route const& r) {
  auto& route_id = tt.route_ids_[r.src_];
  auto const idx = route_id.ids_.store(r.id_);
  route_id.route_id_category_.emplace_back(r.category_);
  route_id.route_id_short_names_.emplace_back(r.short_name_);
  route_id.route_id_long_names_.emplace_back(r.long_name_);
  route_id.route_id_url_.emplace_back(r.url_);
  route_id.route_id_colors_.emplace_back(r.color_);
  route_id.route_id_type_.emplace_back(r.route_type_);
  route_id.route_id_provider_.emplace_back(r.agency_);
  route_id_trips(ctx, r.src_).emplace_back(std::initializer_list<trip_idx_t>{});
  route_id.route_id_ticketing_link_.emplace_back(r.ticketing_link_);
  return idx;
}

trip_idx_t register_trip(timetable& tt, import_context& ctx, trip const& t) {
  auto const trip_idx = trip_idx_t{tt.n_trips()};

  if (t.route_ != route_id_idx_t::invalid()) {  // HRD
    route_id_trips(ctx, t.src_)[t.route_].push_back(trip_idx);
    tt.trip_direction_id_.resize(to_idx(trip_idx) + 1U);
    tt.trip_direction_id_.set(trip_idx, t.direction_ == direction_id_t{1U});
  }
  tt.trip_route_id_.emplace_back(t.route_);

  tt.trip_id_strings_.emplace_back(t.id_);
  tt.trip_id_src_.emplace_back(t.src_);

  tt.trip_short_names_.emplace_back(t.short_name_);
  tt.trip_display_names_.emplace_back(t.display_name_);
  tt.trip_debug_.push_back(t.dbg_);
  ctx.trip_transport_ranges_.emplace_back_empty();

  return trip_idx;
}

std::uint64_t morton_key(geo::latlng const& pos) {
  auto const valid = pos.lat() >= -90.0 && pos.lat() <= 90.0 &&
                     pos.lng() >= -180.0 && pos.lng() <= 180.0;
  return valid ? geo::morton_encode(pos) : 0U;
}

}  // namespace nigiri::loader

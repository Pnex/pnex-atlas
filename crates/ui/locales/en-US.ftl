app-title = PNeX Atlas
common-close = Close
shell-menu = Menu
shell-report = Report a problem
shell-sidebar-collapse = Collapse sidebar
shell-sidebar-expand = Expand sidebar
nav-overview = Overview
nav-group-explore = Explore
nav-search = Search
nav-compare = Compare
theme-label = Theme
theme-light = Light
theme-dark = Dark
theme-auto = Automatic
language-label = Language

overview-title = Overview
overview-intro = This dashboard puts together the tools of the Geocoder, of the Router and of the Basemap.
overview-geocoder = Geocoder (Pelias API)
overview-router = Router (Valhalla API)
overview-basemap = Basemap (map tiles and styles)
overview-on = On
overview-off = Off
overview-replaces = Replaces
overview-tool-directions = Calculate a route between two addresses and read the steps.
overview-tools = Tools
overview-tool-search = Send a request to /v1/place or /v1/reverse and read the result.
overview-tool-compare = Send the same request to two servers and see the differences.
overview-coming = Not yet: the Placeholder demo and the interpolation demo.

search-title = Search
search-text = By name
search-text-label = Address, place or town
search-place = Place
search-reverse = Reverse
search-ids = Gids, separated by commas
search-lat = Latitude
search-lon = Longitude
search-size = Size
search-layers = Layers
search-layers-help = For example: address,venue or locality. Empty: the defaults of the route.
search-send = Send
search-results = { $count ->
    [one] 1 result
   *[other] { $count } results
} in { $ms } ms
search-empty = No result.
search-json = Response (JSON)
col-label = Label
col-layer = Layer
col-source = Source
col-distance = Distance (km)
col-confidence = Confidence
col-gid = Gid

nav-directions = Directions
directions-title = Directions
directions-from = From
directions-to = To
directions-mode = Mode
directions-car = Car
directions-bike = Bicycle
directions-walk = On foot
directions-truck = Truck
directions-motorcycle = Motorcycle
directions-swap = Swap the start and the end
directions-highway = Highway
directions-toll = Toll
directions-ferry = Ferry
directions-help = An address, or a latitude and a longitude. One click on the map gives the start, a second one gives the end.
directions-help-points = A latitude and a longitude, for example 50.85, 4.35. One click on the map gives the start, a second one gives the end.
directions-send = Calculate
directions-loading = The route is being calculated. A first long route can take more than one minute.
directions-routes = Routes
directions-via = via { $street }
directions-busy = the server is busy. Try again in one minute.
directions-too-long = this distance is too long for this mode. The limit is { $km } km.
directions-no-route = no route for this mode. The start or the end can be on a road that is closed to it. Choose a point on a larger street.
directions-not-found = no result for "{ $text }"

compare-title = Compare
compare-a = Server A
compare-b = Server B
compare-request = Request
compare-request-help = A path with its parameters, for example /v1/reverse?point.lat=50.85&point.lon=4.35
compare-send = Compare
compare-same = Same response
compare-different = Different responses
compare-features-same = Same Features in another order
compare-error = The request failed: { $error }

nav-api = API
overview-tool-api = See the compatible APIs (Pelias, Nominatim, Photon, Addok, Valhalla) and try their requests.
api-title = API
api-version = Version
api-download = Download (JSON)
api-open = Open the JSON
api-try = Try
api-param = Parameter
api-in = In
api-type = Type
api-description = Description
api-example = Example
api-required = Required
api-search = Search a route, a parameter or a word
api-count = { $count ->
    [one] 1 route
   *[other] { $count } routes
}
api-none = No route matches the search.

api-compatible-text = A client of one of these products works with Atlas: change only its base URL.
api-post = Try a request with a JSON body
api-send = Send
api-docs = Documentation
api-graphhopper = Atlas does not have the API of GraphHopper. For the same needs, use Valhalla: /route for a route, /isochrone for an area, /sources_to_targets for a matrix.

nav-basemap = Map
overview-tool-basemap = See the map and copy the URLs for your application.
basemap-title = Map
basemap-intro = This is the background map of this server. Your application can use it with MapLibre.
basemap-example = Example with MapLibre
basemap-styles = Styles
basemap-tiles = Map tiles (TileJSON)
basemap-relief = Relief (TileJSON)
basemap-catalog = List of the styles, fonts and icons

nav-about = About Atlas
about-title = About PNeX Atlas
about-what = The map engine of PNeX
about-what-text = PNeX Atlas is part of the PNeX ecosystem. It gives PNeX the search of addresses, the routes and the background map.
about-alone = It also works alone
about-alone-text = You do not need PNeX to use Atlas. It is one open source program that you install on your server, and your applications send their requests to it.
about-does = What it does
about-does-text = Search an address or a place, find the address of a point, calculate routes, travel time areas and matrices, and show a map with the relief. You can start only the parts that you need.
about-not = What it does not do
about-not-text = No live traffic, no timetables of public transport, and no edit of the map data. Atlas reads open data: to correct the map, correct OpenStreetMap.
about-beta = Beta version
about-beta-text = Atlas is young. A result can be incorrect, and the interfaces can still change. Use "Report a problem" to help us.
about-data = Data and licenses
about-data-text = The code has the licenses MIT and Apache 2.0. The data comes from OpenStreetMap and other open sources, each with its own license. If you show the data, you must show the credits.
about-link-pnex = Discover PNeX
about-link-code = Code on GitHub
about-link-data = Data credits

app-title = PNeX Atlas
common-close = Fermer
shell-menu = Menu
shell-dev = Bêta
nav-overview = Vue d'ensemble
nav-group-explore = Explorer
nav-search = Recherche
nav-compare = Comparer
theme-label = Thème
theme-light = Clair
theme-dark = Sombre
theme-auto = Automatique
language-label = Langue

overview-title = Vue d'ensemble
overview-intro = Ce tableau de bord regroupe les outils du géocodeur et des itinéraires.
overview-geocoder = Géocodeur (API Pelias)
overview-router = Itinéraires (API Valhalla)
overview-basemap = Fond de carte (tuiles et styles)
overview-on = Actif
overview-off = Inactif
overview-replaces = Remplace
overview-tool-directions = Calculer un trajet entre deux adresses et lire les étapes.
overview-tools = Outils
overview-tool-search = Envoyer une requête à /v1/place ou /v1/reverse et lire le résultat.
overview-tool-compare = Envoyer la même requête à deux serveurs et voir les différences.
overview-coming = Pas encore : la démo de Placeholder et la démo d'interpolation.

search-title = Recherche
search-text = Par nom
search-text-label = Adresse, lieu ou ville
search-place = Lieu
search-reverse = Inverse
search-ids = Gids, séparés par des virgules
search-lat = Latitude
search-lon = Longitude
search-size = Nombre
search-layers = Couches
search-layers-help = Par exemple : address,venue ou locality. Vide : les valeurs par défaut de la route.
search-send = Envoyer
search-results = { $count ->
    [one] 1 résultat
   *[other] { $count } résultats
} en { $ms } ms
search-empty = Aucun résultat.
search-json = Réponse (JSON)
col-label = Libellé
col-layer = Couche
col-source = Source
col-distance = Distance (km)
col-confidence = Confiance
col-gid = Gid

nav-directions = Itinéraire
directions-title = Itinéraire
directions-from = Départ
directions-to = Arrivée
directions-mode = Mode
directions-car = Voiture
directions-bike = Vélo
directions-walk = À pied
directions-truck = Camion
directions-motorcycle = Moto
directions-swap = Inverser le départ et l'arrivée
directions-highway = Autoroute
directions-toll = Péage
directions-ferry = Ferry
directions-help = Une adresse, ou une latitude et une longitude. Un clic sur la carte donne le départ, un autre donne l'arrivée.
directions-help-points = Une latitude et une longitude, par exemple 50.85, 4.35. Un clic sur la carte donne le départ, un autre donne l'arrivée.
directions-send = Calculer
directions-not-found = aucun résultat pour « { $text } »

compare-title = Comparer
compare-a = Serveur A
compare-b = Serveur B
compare-request = Requête
compare-request-help = Un chemin avec ses paramètres, par exemple /v1/reverse?point.lat=50.85&point.lon=4.35
compare-send = Comparer
compare-same = Réponses identiques
compare-different = Réponses différentes
compare-features-same = Mêmes Features dans un autre ordre
compare-error = La requête a échoué : { $error }

nav-api = API
overview-tool-api = Lire le document OpenAPI des routes et le télécharger.
api-title = API
api-version = Version
api-download = Télécharger (JSON)
api-open = Ouvrir le JSON
api-try = Essayer
api-param = Paramètre
api-in = Où
api-type = Type
api-description = Description
api-example = Exemple
api-required = Obligatoire
api-search = Chercher une route, un paramètre ou un mot
api-count = { $count ->
    [one] 1 route
   *[other] { $count } routes
}
api-none = Aucune route ne correspond à la recherche.

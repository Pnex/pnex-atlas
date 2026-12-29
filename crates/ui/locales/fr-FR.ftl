app-title = PNeX Atlas
common-close = Fermer
shell-menu = Menu
shell-report = Signaler un problème
shell-sidebar-collapse = Réduire le menu
shell-sidebar-expand = Développer le menu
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
overview-intro = Ce tableau de bord regroupe les outils du géocodeur, des itinéraires et du fond de carte.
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
directions-loading = Calcul de l’itinéraire en cours. Un premier long trajet peut prendre plus d’une minute.
directions-routes = Itinéraires
directions-via = via { $street }
directions-busy = le serveur est occupé. Réessayez dans une minute.
directions-too-long = cette distance est trop longue pour ce mode. La limite est de { $km } km.
directions-no-route = aucun itinéraire pour ce mode. Le départ ou l’arrivée est peut-être sur une voie qui lui est interdite. Choisissez un point sur une rue plus grande.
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
overview-tool-api = Voir les API compatibles (Pelias, Nominatim, Photon, Addok, Valhalla) et essayer leurs requêtes.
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

api-compatible-text = Un client de l'un de ces produits fonctionne avec Atlas : il suffit de changer son URL de base.
api-post = Tester une requête avec un corps JSON
api-send = Envoyer
api-docs = Documentation
api-graphhopper = Atlas n'a pas l'API de GraphHopper. Pour les mêmes besoins, utilisez Valhalla : /route pour un trajet, /isochrone pour une zone, /sources_to_targets pour une matrice.

nav-basemap = Carte
overview-tool-basemap = Voir la carte et copier les URL pour votre application.
basemap-title = Carte
basemap-intro = Voici le fond de carte de ce serveur. Votre application peut l'utiliser avec MapLibre.
basemap-example = Exemple avec MapLibre
basemap-styles = Styles
basemap-tiles = Tuiles (TileJSON)
basemap-relief = Relief (TileJSON)
basemap-catalog = Liste des styles, polices et icônes

nav-about = À propos d'Atlas
about-title = À propos de PNeX Atlas
about-what = Le moteur cartographique de PNeX
about-what-text = PNeX Atlas fait partie de l'écosystème PNeX. Il lui fournit la recherche d'adresses, les itinéraires et le fond de carte.
about-alone = Il fonctionne aussi tout seul
about-alone-text = Vous n'avez pas besoin de PNeX pour utiliser Atlas. C'est un programme open source à installer sur votre serveur, et vos applications lui envoient leurs requêtes.
about-does = Ce qu'il fait
about-does-text = Chercher une adresse ou un lieu, trouver l'adresse d'un point, calculer des trajets, des zones de temps de parcours et des matrices, et afficher une carte avec le relief. Vous pouvez démarrer seulement les parties utiles.
about-not = Ce qu'il ne fait pas
about-not-text = Pas de trafic en direct, pas d'horaires de transports en commun, pas de modification des données. Atlas lit des données ouvertes : pour corriger la carte, corrigez OpenStreetMap.
about-beta = Version bêta
about-beta-text = Atlas est jeune. Un résultat peut être faux, et les interfaces peuvent encore changer. Utilisez « Signaler un problème » pour nous aider.
about-data = Données et licences
about-data-text = Le code est sous licences MIT et Apache 2.0. Les données viennent d'OpenStreetMap et d'autres sources ouvertes, chacune avec sa licence. Si vous affichez les données, vous devez afficher les crédits.
about-link-pnex = Découvrir PNeX
about-link-code = Code sur GitHub
about-link-data = Crédits des données

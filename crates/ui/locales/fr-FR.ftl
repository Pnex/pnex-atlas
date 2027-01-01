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
overview-tool-analysis = Calculer les zones accessibles, les temps de trajet et l’ordre des arrêts.
overview-tools = Outils
overview-tool-search = Envoyer une requête à /v1/place ou /v1/reverse et lire le résultat.
overview-tool-compare = Envoyer la même requête à deux serveurs et voir les différences.
overview-coming = Pas encore : la démo d'interpolation.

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
    [one] { $count } résultat
   *[other] { $count } résultats
} en { $ms } ms
search-empty = Aucun résultat.
search-interpolated = Position estimée entre deux maisons voisines : les données n'ont pas ce numéro.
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
directions-truck-start = Départ du camion à { $metres } m de l’adresse
directions-truck-end = Arrêt du camion à { $metres } m de l’arrivée
directions-truck-why = Les rues en ligne pâle entre ce point et l’adresse sont interdites à un camion de 21,8 t et 4,11 m de haut.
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
common-loading = Chargement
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
    [one] { $count } route
   *[other] { $count } routes
}
api-none = Aucune route ne correspond à la recherche.

api-compatible-text = Un client de l'un de ces produits fonctionne avec Atlas : il suffit de changer son URL de base.
api-post = Tester une requête avec un corps JSON
api-send = Envoyer
api-answer = La réponse s'affiche ici.
api-spec-loading = Le Geocoder charge encore ses données : les routes viendront ensuite.
api-retry = Réessayer
api-docs = Documentation

nav-basemap = Carte
overview-tool-basemap = Voir la carte et copier les URL pour votre application.
basemap-title = Carte
basemap-intro = Voici le fond de carte de ce serveur. Votre application peut l'utiliser avec MapLibre.
basemap-example = Exemple avec MapLibre
basemap-styles = Styles
basemap-tiles = Tuiles (TileJSON)
basemap-relief = Relief (TileJSON)
basemap-pmtiles = Fichiers PMTiles
basemap-pmtiles-text = Pour un client qui lit le fichier lui-même, par exemple un globe 3D. Il doit envoyer un en-tête Range.
basemap-catalog = Liste des styles, polices et icônes

nav-about = À propos d'Atlas
about-title = À propos de
about-what = Le moteur cartographique de PNeX
about-what-text = PNeX Atlas fait partie de l'écosystème PNeX. Il lui fournit la recherche d'adresses, les itinéraires et le fond de carte.
about-alone = Il fonctionne aussi tout seul
about-alone-text = Vous n'avez pas besoin de PNeX pour utiliser Atlas. C'est un programme open source à installer sur votre serveur, et vos applications lui envoient leurs requêtes.
about-does = Ce qu'il fait
about-does-text = Chercher une adresse ou un lieu, trouver l'adresse d'un point, calculer des trajets, des zones de temps de parcours et des matrices, et afficher une carte avec le relief. Vous pouvez démarrer seulement les parties utiles.
about-not = Ce qu'il ne fait pas
about-not-text = Pas de trafic en direct, pas de retards de transports en commun, pas de modification des données. Atlas lit des données ouvertes : pour corriger la carte, corrigez OpenStreetMap.
about-beta = Version bêta
about-beta-text = Atlas est jeune. Un résultat peut être faux, et les interfaces peuvent encore changer. Utilisez « Signaler un problème » pour nous aider.
about-data = Données et licences
about-data-text = Le code est sous licences MIT et Apache 2.0. Les données viennent d'OpenStreetMap et d'autres sources ouvertes, chacune avec sa licence. Si vous affichez les données, vous devez afficher les crédits.
about-link-pnex = Découvrir PNeX
about-link-code = Code sur GitHub
about-link-data = Crédits des données
nav-analysis = Analyse
analysis-title = Analyse
analysis-isochrone = Isochrone
analysis-matrix = Matrice
analysis-optimization = Optimisation
analysis-minutes = Minutes, séparées par des virgules
analysis-minutes-error = donnez de 1 à 4 nombres de minutes, de 1 à 120, séparés par des virgules.
analysis-isochrone-help = Cliquez sur la carte : les zones montrent où l'on peut aller depuis ce point en ces durées.
analysis-matrix-help = Cliquez sur la carte pour ajouter les lieux (au plus { $max }). Le tableau donne le temps et la distance de chaque lieu vers chaque lieu.
analysis-optimization-help = Cliquez sur la carte : le premier lieu est le dépôt du véhicule, les autres sont les arrêts (au plus { $max }). VROOM donne le meilleur ordre des arrêts.
analysis-clear = Effacer
analysis-loading = Le calcul est en cours.
analysis-contour = { $minutes } min
analysis-unassigned = { $count ->
    [one] 1 arrêt n'a pas de route
   *[other] { $count } arrêts n'ont pas de route
}
analysis-stop = Arrêt { $id }
analysis-start = Départ du dépôt
analysis-end = Retour au dépôt
search-structured = Structurée
search-nearby = À proximité
search-parse = Parties d'adresse
search-parse-help = libpostal donne les parties de l'adresse, et Placeholder donne les zones administratives du texte.
search-nearby-help = Les lieux proches du point. Un clic sur la carte donne le point. Catégories : par exemple food,transport.
search-categories = Catégories
search-part-address = Adresse
search-part-locality = Localité
search-part-region = Région
search-part-postalcode = Code postal
search-part-country = Pays
api-atlas-live = /health/live donne 200 tant que le processus répond. Kubernetes redémarre le pod s'il s'arrête.
api-atlas-ready = /health/ready donne 200 quand tous les Services actifs ont leurs données, sinon 503 avec l'état de chacun. Un load balancer n'envoie les requêtes qu'après 200.
api-atlas-metrics = /metrics donne les compteurs des requêtes et du Cache au format texte de Prometheus, pour tout le serveur.
tool-map = Carte
tool-json = JSON
tool-no-json = Pas encore de réponse.
search-by = Chercher par

nav-batch = Fichier CSV
overview-tool-batch = Géocoder toutes les lignes d’un fichier CSV et télécharger le résultat.
profile-title = Altitude
profile-summary = Profil d’altitude : { $up } de montée, { $down } de descente, de { $low } à { $high }.
along-title = Sur la route
along-fuel = Carburant
along-charging = Recharge
along-food = Restaurants
along-supermarket = Supermarchés
along-hotel = Hôtels
along-pharmacy = Pharmacies
along-shops = Commerces
along-health = Santé
along-loading = Calcul des détours en cours.
along-empty = Aucun lieu à moins de 5 minutes de détour.
along-from-start = à { $km } km du départ
analysis-address = Ajouter une adresse
batch-title = Fichier CSV
batch-kind = Le fichier contient
batch-search = des adresses
batch-reverse = des positions
batch-file = Fichier
batch-search-help = La première ligne donne les noms des colonnes. 10 Mo au plus.
batch-reverse-help = Les colonnes latitude et longitude sont nécessaires. 10 Mo au plus.
batch-columns = Colonnes de l’adresse
batch-send = Géocoder
batch-loading = Le fichier est en cours de traitement.
batch-found = { $found } lignes sur { $total } ont un résultat.
batch-download = Télécharger le résultat
batch-more = La liste montre les { $max } premières lignes. Le fichier les contient toutes.

analysis-visibility = Visibilité
analysis-sight = Vue directe
analysis-height = Hauteur des yeux (m)
analysis-radius = Rayon (km)
analysis-visibility-help = Cliquez sur la carte : la zone colorée montre le sol visible depuis ce point (50 km au plus). Le calcul ne connaît ni les bâtiments ni les arbres.
analysis-sight-help = Cliquez sur deux points de la carte : la réponse dit s’ils se voient. Le calcul ne connaît ni les bâtiments ni les arbres.
analysis-visible-share = de la zone est visible
analysis-ground = Altitude du sol : { $height } m
analysis-sight-yes = Les deux points se voient
analysis-sight-no = Le relief cache la vue
analysis-obstacle = Obstacle
analysis-obstacle-at = À { $km } km du premier point, le sol est à { $ground } m, soit { $above } m au-dessus de la ligne de vue.
analysis-sight-distance = Distance : { $km } km
context-road = Route
context-time-zone = Fuseau horaire
context-road-no-name = sans nom
context-limit = { $kmh } km/h
context-no-limit = sans limite
api-atlas-context = /context donne les informations d’un point : zones administratives, adresse, altitude, route la plus proche et sa vitesse limite. Un service éteint n’a pas de partie.

directions-stop = Étape { $number }
directions-stop-add = + Ajouter une étape
directions-stop-remove = Supprimer l’étape { $number }
along-add = Ajouter { $name } comme étape

map-image = Télécharger l’image (PNG)

overview-transit = Transports publics (API MOTIS)
directions-transit = Transports publics
transit-when = Moment du trajet
transit-time = Date et heure, dans le fuseau du départ
transit-now = Partir maintenant
transit-depart = Partir à
transit-arrive = Arriver avant
transit-earlier = ↑ Plus tôt
transit-later = ↓ Plus tard
transit-transfers = { $count ->
    [0] direct
    [one] { $count } correspondance
   *[other] { $count } correspondances
}
transit-stops = { $count ->
    [one] { $count } arrêt
   *[other] { $count } arrêts
}
transit-track = quai { $number }
transit-walk-to = Marcher jusqu’à { $place }
transit-walk-end = Marcher jusqu’à l’arrivée
transit-credits = Sources des horaires
transit-no-stops = les transports publics n’acceptent pas d’étape. Supprimez les étapes.
transit-no-date = les horaires de ce serveur n’ont pas cette date.
transit-none = aucun trajet en transports publics. Les arrêts sont peut-être à plus de 15 minutes à pied.
transit-wrong-time = la date n’est pas correcte.
transit-train = Train
transit-tram = Tram
transit-subway = Métro
transit-bus = Bus
transit-coach = Car
transit-ferry = Bateau
transit-airplane = Avion
transit-lift = Funiculaire ou téléphérique
transit-other = Transport
transit-departures = Prochains départs

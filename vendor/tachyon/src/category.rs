//! What people call a kind of object: "pharmacy" finds every amenity=pharmacy, named or not.
//!
//! English words apply everywhere, the others in the shards of countries where the language is spoken.
use crate::text::{DE, ES, FR, IT, NL, PL, PT, RU, TR};

type Row = (&'static str, &'static str, &'static [&'static str], &'static [&'static str]);

// (key, value, English, German)
const ROWS: &[Row] = &[
    ("shop", "supermarket", &["supermarket", "grocery"], &["supermarkt", "lebensmittel"]),
    ("shop", "convenience", &["convenience", "grocery"], &["nahversorger", "greissler", "lebensmittel"]),
    ("amenity", "pharmacy", &["pharmacy", "chemist", "drugstore"], &["apotheke"]),
    ("amenity", "fuel", &["fuel", "gas", "petrol"], &["tankstelle"]),
    ("amenity", "hospital", &["hospital"], &["krankenhaus", "spital", "klinik"]),
    ("amenity", "clinic", &["clinic"], &["klinik", "ambulanz"]),
    ("shop", "bakery", &["bakery"], &["backerei", "backer"]),
    ("amenity", "restaurant", &["restaurant"], &["restaurant", "gasthaus", "lokal"]),
    ("amenity", "cafe", &["cafe", "coffee"], &["cafe", "kaffeehaus", "kaffee"]),
    ("amenity", "bar", &["bar"], &["bar", "lokal"]),
    ("amenity", "pub", &["pub"], &["pub", "beisl", "kneipe", "lokal"]),
    ("amenity", "biergarten", &["biergarten"], &["biergarten", "gastgarten"]),
    ("amenity", "fast_food", &["fast food"], &["imbiss", "fastfood"]),
    ("amenity", "ice_cream", &["ice cream"], &["eis", "eissalon", "eisdiele"]),
    ("amenity", "bank", &["bank"], &["bank"]),
    ("amenity", "atm", &["atm", "cash"], &["bankomat", "geldautomat"]),
    ("amenity", "post_office", &["post office", "post"], &["post", "postamt", "postfiliale"]),
    ("amenity", "police", &["police"], &["polizei"]),
    ("amenity", "fire_station", &["fire station"], &["feuerwehr"]),
    ("amenity", "townhall", &["town hall", "city hall"], &["rathaus", "gemeindeamt"]),
    ("amenity", "parking", &["parking", "car park"], &["parkplatz", "parkhaus", "garage"]),
    ("amenity", "toilets", &["toilets", "toilet", "restroom"], &["wc", "toilette"]),
    ("amenity", "place_of_worship", &["church", "mosque", "temple", "synagogue"], &["kirche"]),
    ("amenity", "school", &["school"], &["schule"]),
    ("amenity", "kindergarten", &["kindergarten", "preschool"], &["kindergarten"]),
    ("amenity", "university", &["university"], &["universitat", "uni"]),
    ("amenity", "library", &["library"], &["bibliothek", "bucherei"]),
    ("amenity", "cinema", &["cinema", "movie theater"], &["kino"]),
    ("amenity", "theatre", &["theatre", "theater"], &["theater"]),
    ("amenity", "doctors", &["doctor", "doctors"], &["arzt"]),
    ("amenity", "dentist", &["dentist"], &["zahnarzt"]),
    ("amenity", "veterinary", &["vet", "veterinary"], &["tierarzt"]),
    ("amenity", "charging_station", &["charging station", "charger"], &["ladestation"]),
    ("amenity", "bicycle_rental", &["bike rental", "bicycle rental"], &["leihrad", "radverleih"]),
    ("amenity", "car_wash", &["car wash"], &["waschanlage"]),
    ("amenity", "taxi", &["taxi"], &["taxi", "taxistand"]),
    ("amenity", "marketplace", &["market"], &["markt"]),
    ("amenity", "embassy", &["embassy"], &["botschaft"]),
    ("office", "diplomatic", &["embassy"], &["botschaft"]),
    ("amenity", "drinking_water", &["drinking water"], &["trinkbrunnen", "trinkwasser"]),
    ("tourism", "hotel", &["hotel"], &["hotel"]),
    ("tourism", "hostel", &["hostel"], &["hostel", "jugendherberge"]),
    ("tourism", "guest_house", &["guest house"], &["pension", "gasthof"]),
    ("tourism", "museum", &["museum"], &["museum"]),
    ("tourism", "zoo", &["zoo"], &["zoo", "tiergarten"]),
    ("tourism", "viewpoint", &["viewpoint"], &["aussicht", "aussichtspunkt"]),
    ("tourism", "camp_site", &["campsite", "camping"], &["campingplatz", "camping"]),
    ("shop", "hairdresser", &["hairdresser", "barber"], &["friseur", "frisor"]),
    ("shop", "chemist", &["chemist", "drugstore"], &["drogerie"]),
    ("shop", "doityourself", &["hardware store", "diy"], &["baumarkt"]),
    ("shop", "hardware", &["hardware store"], &["baumarkt"]),
    ("shop", "butcher", &["butcher"], &["fleischer", "fleischhauer", "metzger"]),
    ("shop", "kiosk", &["kiosk"], &["trafik", "kiosk"]),
    ("shop", "tobacco", &["tobacco"], &["trafik", "tabak"]),
    ("shop", "florist", &["florist", "flowers"], &["blumen", "florist"]),
    ("shop", "books", &["bookshop", "bookstore", "books"], &["buchhandlung", "bucher"]),
    ("shop", "optician", &["optician"], &["optiker"]),
    ("shop", "mall", &["mall", "shopping centre"], &["einkaufszentrum"]),
    ("shop", "bicycle", &["bike shop", "bicycle shop"], &["fahrradgeschaft", "radgeschaft"]),
    ("leisure", "playground", &["playground"], &["spielplatz"]),
    ("leisure", "swimming_pool", &["swimming pool", "pool"], &["bad", "schwimmbad", "hallenbad", "freibad"]),
    ("leisure", "water_park", &["water park"], &["bad", "schwimmbad"]),
    ("amenity", "public_bath", &["bath"], &["bad", "schwimmbad"]),
    ("leisure", "park", &["park"], &["park"]),
    ("leisure", "fitness_centre", &["gym", "fitness"], &["fitness", "fitnessstudio"]),
    ("railway", "station", &["station", "train station"], &["bahnhof", "station"]),
    ("railway", "halt", &["station", "train station"], &["bahnhof", "station"]),
    ("public_transport", "station", &["station"], &["station"]),
    ("highway", "bus_stop", &["bus stop"], &["haltestelle", "station"]),
    ("railway", "tram_stop", &["tram stop"], &["haltestelle", "station"]),
    ("public_transport", "platform", &["stop"], &["haltestelle", "station"]),
    ("public_transport", "stop_position", &["stop"], &["haltestelle", "station"]),
    ("aeroway", "aerodrome", &["airport"], &["flughafen", "flugplatz"]),
    ("natural", "peak", &["peak", "mountain"], &["gipfel", "berg"]),
];

type ExtraRow = (&'static str, &'static str, &'static [(u64, &'static [&'static str])]);

// Additional per-language navigation POI synonyms (FR, ES, IT, NL, PL, RU, TR, PT).
// Each language only activates in shards whose `langs` bitmask enables that language.
const EXTRA_ROWS: &[ExtraRow] = &[
    ("shop", "supermarket", &[
        (FR, &["supermarche", "epicerie"]),
        (ES, &["supermercado"]),
        (IT, &["supermercato"]),
        (NL, &["supermarkt"]),
        (PL, &["supermarket", "sklep"]),
        (RU, &["супермаркет", "продукты", "магазин"]),
        (TR, &["supermarket", "market"]),
        (PT, &["supermercado", "mercado"]),
    ]),
    ("amenity", "pharmacy", &[
        (FR, &["pharmacie"]),
        (ES, &["farmacia"]),
        (IT, &["farmacia"]),
        (NL, &["apotheek"]),
        (PL, &["apteka"]),
        (RU, &["аптека"]),
        (TR, &["eczane"]),
        (PT, &["farmacia", "drogaria"]),
    ]),
    ("amenity", "fuel", &[
        (FR, &["essence", "station service", "carburant"]),
        (ES, &["gasolinera", "bencinera", "combustible"]),
        (IT, &["benzinaio", "distributore", "carburante"]),
        (NL, &["tankstation", "benzinepomp"]),
        (PL, &["stacja paliw", "stacja benzynowa"]),
        (RU, &["азс", "заправка"]),
        (TR, &["benzinlik", "akaryakit"]),
        (PT, &["posto de gasolina", "gasolina", "combustivel"]),
    ]),
    ("amenity", "charging_station", &[
        (FR, &["borne de recharge", "recharge"]),
        (ES, &["cargador", "electrolinera"]),
        (IT, &["colonnina", "ricarica"]),
        (NL, &["laadpaal", "laadstation"]),
        (PL, &["ladowarka"]),
        (RU, &["зарядка", "зарядная станция"]),
        (TR, &["sarj istasyonu"]),
        (PT, &["carregador", "posto de recarga"]),
    ]),
    ("amenity", "hospital", &[
        (FR, &["hopital", "clinique"]),
        (ES, &["hospital", "clinica"]),
        (IT, &["ospedale"]),
        (NL, &["ziekenhuis"]),
        (PL, &["szpital"]),
        (RU, &["больница", "госпиталь"]),
        (TR, &["hastane"]),
        (PT, &["hospital"]),
    ]),
    ("amenity", "clinic", &[
        (FR, &["clinique"]),
        (ES, &["clinica"]),
        (IT, &["clinica", "ambulatorio"]),
        (NL, &["kliniek"]),
        (PL, &["przychodnia", "klinika"]),
        (RU, &["клиника", "поликлиника"]),
        (TR, &["klinik", "poliklinik"]),
        (PT, &["clinica"]),
    ]),
    ("shop", "bakery", &[
        (FR, &["boulangerie", "patisserie"]),
        (ES, &["panaderia"]),
        (IT, &["panificio", "forno", "panetteria"]),
        (NL, &["bakker", "bakkerij"]),
        (PL, &["piekarnia"]),
        (RU, &["пекарня", "булочная"]),
        (TR, &["firin", "pastane"]),
        (PT, &["padaria", "panificadora"]),
    ]),
    ("amenity", "restaurant", &[
        (FR, &["restaurant", "brasserie", "bistrot"]),
        (ES, &["restaurante"]),
        (IT, &["ristorante", "trattoria", "osteria", "pizzeria"]),
        (NL, &["restaurant"]),
        (PL, &["restauracja"]),
        (RU, &["ресторан", "столовая"]),
        (TR, &["restoran", "lokanta"]),
        (PT, &["restaurante"]),
    ]),
    ("amenity", "cafe", &[
        (FR, &["cafe"]),
        (ES, &["cafeteria", "cafe"]),
        (IT, &["caffe", "bar"]),
        (NL, &["cafe", "koffie"]),
        (PL, &["kawiarnia"]),
        (RU, &["кафе", "кофейня"]),
        (TR, &["kafe", "kahve"]),
        (PT, &["cafe", "cafeteria"]),
    ]),
    ("amenity", "bank", &[
        (FR, &["banque"]),
        (ES, &["banco"]),
        (IT, &["banca"]),
        (NL, &["bank"]),
        (PL, &["bank"]),
        (RU, &["банк"]),
        (TR, &["banka"]),
        (PT, &["banco"]),
    ]),
    ("amenity", "atm", &[
        (FR, &["distributeur", "dab"]),
        (ES, &["cajero"]),
        (IT, &["bancomat"]),
        (NL, &["geldautomaat", "pinautomaat"]),
        (PL, &["bankomat"]),
        (RU, &["банкомат"]),
        (TR, &["atm", "bankamatik"]),
        (PT, &["caixa eletronico", "multibanco"]),
    ]),
    ("amenity", "post_office", &[
        (FR, &["poste", "bureau de poste"]),
        (ES, &["correos"]),
        (IT, &["poste", "ufficio postale"]),
        (NL, &["postkantoor"]),
        (PL, &["poczta"]),
        (RU, &["почта"]),
        (TR, &["postane", "ptt"]),
        (PT, &["correios"]),
    ]),
    ("amenity", "police", &[
        (FR, &["police", "commissariat", "gendarmerie"]),
        (ES, &["policia", "comisaria"]),
        (IT, &["polizia", "carabinieri"]),
        (NL, &["politie"]),
        (PL, &["policja"]),
        (RU, &["полиция"]),
        (TR, &["polis", "karakol"]),
        (PT, &["policia", "delegacia"]),
    ]),
    ("amenity", "parking", &[
        (FR, &["parking", "stationnement"]),
        (ES, &["aparcamiento", "estacionamiento", "parking"]),
        (IT, &["parcheggio"]),
        (NL, &["parkeren", "parkeerplaats", "parkeergarage"]),
        (PL, &["parking"]),
        (RU, &["парковка", "стоянка"]),
        (TR, &["otopark"]),
        (PT, &["estacionamento"]),
    ]),
    ("amenity", "toilets", &[
        (FR, &["toilettes", "wc"]),
        (ES, &["banos", "aseos", "wc"]),
        (IT, &["bagni", "bagno", "wc"]),
        (NL, &["toilet", "wc"]),
        (PL, &["toaleta", "wc"]),
        (RU, &["туалет"]),
        (TR, &["tuvalet", "wc"]),
        (PT, &["banheiro", "wc"]),
    ]),
    ("amenity", "school", &[
        (FR, &["ecole", "lycee", "college"]),
        (ES, &["escuela", "colegio"]),
        (IT, &["scuola", "liceo"]),
        (NL, &["school"]),
        (PL, &["szkola"]),
        (RU, &["школа"]),
        (TR, &["okul"]),
        (PT, &["escola", "colegio"]),
    ]),
    ("amenity", "university", &[
        (FR, &["universite"]),
        (ES, &["universidad"]),
        (IT, &["universita"]),
        (NL, &["universiteit"]),
        (PL, &["uniwersytet"]),
        (RU, &["университет", "вуз"]),
        (TR, &["universite"]),
        (PT, &["universidade"]),
    ]),
    ("amenity", "library", &[
        (FR, &["bibliotheque", "mediatheque"]),
        (ES, &["biblioteca"]),
        (IT, &["biblioteca"]),
        (NL, &["bibliotheek"]),
        (PL, &["biblioteka"]),
        (RU, &["библиотека"]),
        (TR, &["kutuphane"]),
        (PT, &["biblioteca"]),
    ]),
    ("amenity", "cinema", &[
        (FR, &["cinema"]),
        (ES, &["cine"]),
        (IT, &["cinema"]),
        (NL, &["bioscoop"]),
        (PL, &["kino"]),
        (RU, &["кинотеатр", "кино"]),
        (TR, &["sinema"]),
        (PT, &["cinema"]),
    ]),
    ("amenity", "doctors", &[
        (FR, &["medecin", "docteur"]),
        (ES, &["medico", "doctor"]),
        (IT, &["medico", "dottore"]),
        (NL, &["huisarts", "dokter", "arts"]),
        (PL, &["lekarz"]),
        (RU, &["врач", "доктор"]),
        (TR, &["doktor"]),
        (PT, &["medico"]),
    ]),
    ("amenity", "dentist", &[
        (FR, &["dentiste"]),
        (ES, &["dentista"]),
        (IT, &["dentista"]),
        (NL, &["tandarts"]),
        (PL, &["dentysta", "stomatolog"]),
        (RU, &["стоматолог"]),
        (TR, &["disci"]),
        (PT, &["dentista"]),
    ]),
    ("tourism", "hotel", &[
        (FR, &["hotel"]),
        (ES, &["hotel"]),
        (IT, &["albergo", "hotel"]),
        (NL, &["hotel"]),
        (PL, &["hotel"]),
        (RU, &["отель", "гостиница"]),
        (TR, &["otel"]),
        (PT, &["hotel"]),
    ]),
    ("tourism", "museum", &[
        (FR, &["musee"]),
        (ES, &["museo"]),
        (IT, &["museo"]),
        (NL, &["museum"]),
        (PL, &["muzeum"]),
        (RU, &["музей"]),
        (TR, &["muze"]),
        (PT, &["museu"]),
    ]),
    ("shop", "hairdresser", &[
        (FR, &["coiffeur"]),
        (ES, &["peluqueria"]),
        (IT, &["parrucchiere", "barbiere"]),
        (NL, &["kapper"]),
        (PL, &["fryzjer"]),
        (RU, &["парикмахерская"]),
        (TR, &["kuafor", "berber"]),
        (PT, &["cabeleireiro", "barbearia"]),
    ]),
    ("shop", "florist", &[
        (FR, &["fleuriste"]),
        (ES, &["floristeria"]),
        (IT, &["fioraio", "fiorista"]),
        (NL, &["bloemist"]),
        (PL, &["kwiaciarnia"]),
        (RU, &["цветы"]),
        (TR, &["cicekci"]),
        (PT, &["floricultura"]),
    ]),
    ("shop", "books", &[
        (FR, &["librairie"]),
        (ES, &["libreria"]),
        (IT, &["libreria"]),
        (NL, &["boekwinkel", "boekhandel"]),
        (PL, &["ksiegarnia"]),
        (RU, &["книжный"]),
        (TR, &["kitapci"]),
        (PT, &["livraria"]),
    ]),
    ("shop", "mall", &[
        (FR, &["centre commercial"]),
        (ES, &["centro comercial"]),
        (IT, &["centro commerciale"]),
        (NL, &["winkelcentrum"]),
        (PL, &["galeria handlowa", "centrum handlowe"]),
        (RU, &["торговый центр", "тц"]),
        (TR, &["avm", "alisveris merkezi"]),
        (PT, &["shopping", "centro comercial"]),
    ]),
    ("leisure", "park", &[
        (FR, &["parc", "jardin"]),
        (ES, &["parque"]),
        (IT, &["parco", "giardino"]),
        (NL, &["park"]),
        (PL, &["park"]),
        (RU, &["парк"]),
        (TR, &["park"]),
        (PT, &["parque"]),
    ]),
    ("leisure", "fitness_centre", &[
        (FR, &["salle de sport", "gym"]),
        (ES, &["gimnasio"]),
        (IT, &["palestra"]),
        (NL, &["sportschool", "fitness"]),
        (PL, &["silownia"]),
        (RU, &["фитнес", "спортзал"]),
        (TR, &["spor salonu"]),
        (PT, &["academia", "ginasio"]),
    ]),
    ("railway", "station", &[
        (FR, &["gare"]),
        (ES, &["estacion"]),
        (IT, &["stazione"]),
        (NL, &["station", "treinstation"]),
        (PL, &["dworzec", "stacja"]),
        (RU, &["вокзал", "станция"]),
        (TR, &["gar", "istasyon"]),
        (PT, &["estacao"]),
    ]),
    ("railway", "halt", &[
        (FR, &["gare"]),
        (ES, &["estacion"]),
        (IT, &["stazione"]),
        (NL, &["station"]),
        (PL, &["stacja"]),
        (RU, &["станция"]),
        (TR, &["istasyon"]),
        (PT, &["estacao"]),
    ]),
    ("highway", "bus_stop", &[
        (FR, &["arret de bus", "bus"]),
        (ES, &["parada", "autobus"]),
        (IT, &["fermata", "autobus"]),
        (NL, &["bushalte", "halte"]),
        (PL, &["przystanek"]),
        (RU, &["остановка"]),
        (TR, &["durak", "otobus duragi"]),
        (PT, &["parada", "ponto de onibus"]),
    ]),
    ("aeroway", "aerodrome", &[
        (FR, &["aeroport"]),
        (ES, &["aeropuerto"]),
        (IT, &["aeroporto"]),
        (NL, &["luchthaven", "vliegveld"]),
        (PL, &["lotnisko"]),
        (RU, &["аэропорт"]),
        (TR, &["havalimani", "havaalani"]),
        (PT, &["aeroporto"]),
    ]),
];

/// 1: a main object searched by name, -1: an accessory usually named after a nearby object, 0: neither.
pub fn tier(key: &str, value: &str) -> i8 {
    match (key, value) {
        ("historic", "boundary_stone" | "milestone" | "marker") => 0,
        ("tourism", "attraction" | "museum" | "zoo" | "theme_park" | "gallery" | "aquarium")
        | ("historic", _)
        | ("amenity", "place_of_worship" | "theatre" | "townhall" | "university" | "arts_centre" | "concert_hall")
        | ("building", "cathedral" | "church" | "chapel" | "mosque" | "synagogue" | "temple" | "castle" | "palace")
        | ("building", "public" | "government" | "civic" | "museum" | "train_station" | "stadium" | "tower")
        | ("leisure", "park" | "stadium" | "garden")
        | ("railway", "station")
        | ("aeroway", "aerodrome")
        | ("man_made", "tower" | "lighthouse" | "bridge" | "windmill") => 1,
        ("information" | "emergency" | "entrance" | "barrier" | "advertising" | "vending" | "disused", _)
        | ("tourism", "information")
        | ("railway", "platform" | "stop" | "signal_box" | "signal" | "switch" | "buffer_stop" | "tram_stop" | "subway_entrance")
        | ("public_transport", "platform" | "stop_position" | "stop_area")
        | ("highway", "platform" | "bus_stop" | "street_lamp")
        | ("amenity", "parking" | "parking_entrance" | "parking_space" | "bicycle_parking" | "motorcycle_parking")
        | ("amenity", "charging_station" | "car_sharing" | "vending_machine" | "waste_basket" | "bench" | "post_box")
        | ("amenity", "atm" | "telephone" | "recycling" | "shelter" | "fountain" | "drinking_water" | "toilets")
        | ("shop", "ticket")
        | ("landuse", "construction")
        | ("man_made", "survey_point" | "flagpole" | "monitoring_station" | "street_cabinet") => -1,
        _ => 0,
    }
}

/// The category words of a class under a shard's languages, as written (not yet folded).
pub fn words(key: &str, value: &str, langs: u64) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (k, v, en, de) in ROWS {
        if *k == key && *v == value {
            out.extend_from_slice(en);
            if langs & DE != 0 {
                out.extend_from_slice(de);
            }
        }
    }
    if langs & (FR | ES | IT | NL | PL | RU | TR | PT) != 0 {
        for (k, v, cols) in EXTRA_ROWS {
            if *k == key && *v == value {
                for &(flag, ws) in *cols {
                    if langs & flag != 0 {
                        out.extend_from_slice(ws);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::EN;

    #[test]
    fn multilingual_categories_are_language_gated() {
        assert_eq!(words("amenity", "pharmacy", DE), vec!["pharmacy", "chemist", "drugstore", "apotheke"]);
        assert_eq!(words("amenity", "pharmacy", EN), vec!["pharmacy", "chemist", "drugstore"]);
        assert!(words("amenity", "pharmacy", FR).contains(&"pharmacie"));
        assert!(words("amenity", "pharmacy", ES).contains(&"farmacia"));
        assert!(words("amenity", "pharmacy", NL).contains(&"apotheek"));
        assert!(words("amenity", "pharmacy", PL).contains(&"apteka"));
        assert!(words("amenity", "pharmacy", RU).contains(&"аптека"));
        assert!(words("amenity", "pharmacy", TR).contains(&"eczane"));
        assert!(words("shop", "bakery", FR).contains(&"boulangerie"));
        assert!(words("amenity", "hospital", NL).contains(&"ziekenhuis"));
        assert!(words("railway", "station", FR).contains(&"gare"));
        assert!(words("aeroway", "aerodrome", PT).contains(&"aeroporto"));
    }
}

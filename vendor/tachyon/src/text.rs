//! How names and typed text become comparable words.
//!
//! Every name and every query goes through the same steps: lower case, accents off, a few letters written out
//! (ß as ss, æ as ae), anything that is not a letter or a digit becomes a space. Scripts without spaces between
//! words (Chinese, Japanese, Thai, Khmer, Lao, Burmese) are cut into overlapping pairs of characters. On top of
//! that a shard can turn on rules of the languages spoken in its country: abbreviations ("Str." is "Straße",
//! "Street" is "St"), umlauts written out ("oe" as "ö"), and compound street names split before their last part.
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

pub const DE: u64 = 1 << 0;
pub const EN: u64 = 1 << 1;
pub const FR: u64 = 1 << 2;
pub const NL: u64 = 1 << 3;
pub const ES: u64 = 1 << 4;
pub const PT: u64 = 1 << 5;
pub const IT: u64 = 1 << 6;
pub const PL: u64 = 1 << 7;
pub const CS: u64 = 1 << 8;
pub const SK: u64 = 1 << 9;
pub const RU: u64 = 1 << 10;
pub const UK: u64 = 1 << 11;
pub const KK: u64 = 1 << 12;
pub const TR: u64 = 1 << 13;
pub const BG: u64 = 1 << 14;
pub const YU: u64 = 1 << 15;
pub const RO: u64 = 1 << 16;
pub const HU: u64 = 1 << 17;
pub const EL: u64 = 1 << 18;
pub const SV: u64 = 1 << 19;
pub const NO: u64 = 1 << 20;
pub const DA: u64 = 1 << 21;
pub const FI: u64 = 1 << 22;
pub const LT: u64 = 1 << 23;
pub const LV: u64 = 1 << 24;
pub const ET: u64 = 1 << 25;
pub const ID: u64 = 1 << 26;
pub const VI: u64 = 1 << 27;
pub const AR: u64 = 1 << 28;
pub const HE: u64 = 1 << 29;
pub const UZ: u64 = 1 << 30;
pub const AZ: u64 = 1 << 31;
pub const IS: u64 = 1 << 32;
pub const SQ: u64 = 1 << 33;
pub const KA: u64 = 1 << 34;
pub const HY: u64 = 1 << 35;
pub const FA: u64 = 1 << 36;
pub const TH: u64 = 1 << 37;
pub const KO: u64 = 1 << 38;
pub const TL: u64 = 1 << 39;

/// Languages whose built-in rules strictly expand abbreviations to full OSM words (never shortening or
/// altering full words), so they can safely be activated at query time on existing shards built with `langs = 0`.
pub const EXPAND_ONLY_LANGS: u64 = PL
    | CS
    | SK
    | RU
    | UK
    | KK
    | TR
    | BG
    | YU
    | RO
    | HU
    | EL
    | SV
    | NO
    | DA
    | FI
    | LT
    | LV
    | ET
    | ID
    | VI
    | AR
    | HE
    | UZ
    | AZ
    | IS
    | SQ
    | KA
    | HY
    | FA
    | TH
    | KO
    | TL;

/// All built-in language flags combined.
pub const ALL_LANGS: u64 = DE | EN | FR | NL | ES | PT | IT | EXPAND_ONLY_LANGS;

/// The language rules a country's shard turns on.
pub fn country_langs(cc: &str) -> u64 {
    match cc {
        "de" | "at" | "li" => DE,
        "ch" => DE | FR | IT,
        "lu" => DE | FR,
        "be" => NL | FR,
        "nl" | "sr" => NL,
        "fr" | "mc" | "sn" | "ci" | "ml" | "bf" | "ne" | "tg" | "bj" | "cm" | "ga" | "cg" | "cd" | "mg" | "ht" => FR,
        "gb" | "ie" | "us" | "au" | "nz" | "za" | "in" | "sg" | "ng" | "gh" | "ke" | "jm" | "im" | "gg" | "je" => EN,
        "ph" => EN | TL,
        "ca" => EN | FR,
        "es" | "mx" | "ar" | "cl" | "co" | "pe" | "ve" | "ec" | "bo" | "py" | "uy" | "cr" | "pa" | "gt" | "hn" | "ni" | "sv" | "do"
        | "cu" => ES,
        "pt" | "br" | "ao" | "mz" => PT,
        "it" | "sm" | "va" => IT,
        "pl" => PL,
        "cz" => CS,
        "sk" => SK,
        "ru" | "by" | "kg" | "tj" => RU,
        "ua" => UK,
        "kz" => KK | RU,
        "tr" => TR,
        "bg" => BG,
        "rs" | "hr" | "ba" | "me" | "si" | "mk" => YU,
        "ro" | "md" => RO,
        "hu" => HU,
        "gr" => EL,
        "cy" => EL | TR,
        "se" => SV,
        "no" => NO,
        "dk" | "fo" | "gl" => DA,
        "fi" => FI | SV,
        "lt" => LT,
        "lv" => LV,
        "ee" => ET,
        "id" | "my" | "bn" => ID,
        "vn" => VI,
        "sa" | "ae" | "eg" | "ma" | "dz" | "tn" | "jo" | "lb" | "iq" | "kw" | "qa" | "bh" | "om" | "ye" | "sy" | "ly" | "ps" | "sd" => AR,
        "il" => HE | AR,
        "uz" => UZ | RU,
        "az" => AZ,
        "is" => IS,
        "al" | "xk" => SQ,
        "ge" => KA,
        "am" => HY,
        "ir" | "af" => FA,
        "th" => TH,
        "kr" => KO,
        _ => 0,
    }
}

pub fn is_ngram_script(c: char) -> bool {
    matches!(c as u32,
        0x0E00..=0x0EFF      // Thai, Lao
        | 0x1000..=0x109F    // Burmese
        | 0x1780..=0x17FF    // Khmer
        | 0x3040..=0x30FF    // Hiragana, Katakana
        | 0xFF66..=0xFF9F    // Half-width Katakana
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F // Han
    )
}

/// Half-width katakana (U+FF66..=U+FF9D) mapped to hiragana (U+FF70 is the long-vowel bar, dropped).
const HALFWIDTH_KANA: [char; 56] = [
    'を', 'ぁ', 'ぃ', 'ぅ', 'ぇ', 'ぉ', 'ゃ', 'ゅ', 'ょ', 'っ', 'ー', 'あ', 'い', 'う', 'え', 'お', 'か', 'き', 'く', 'け', 'こ', 'さ', 'し', 'す',
    'せ', 'そ', 'た', 'ち', 'つ', 'て', 'と', 'な', 'に', 'ぬ', 'ね', 'の', 'は', 'ひ', 'ふ', 'へ', 'ほ', 'ま', 'み', 'む', 'め', 'も', 'や', 'ゆ',
    'よ', 'ら', 'り', 'る', 'れ', 'ろ', 'わ', 'ん',
];

/// Lower case, accents off, anything but letters and digits a space, single spaces.
pub fn fold(t: &str) -> String {
    if t.is_ascii() {
        let mut out = String::with_capacity(t.len());
        let mut prev_space = true;
        for b in t.bytes() {
            if b.is_ascii_alphanumeric() {
                out.push(b.to_ascii_lowercase() as char);
                prev_space = false;
            } else if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        }
        if out.ends_with(' ') {
            out.pop();
        }
        return out;
    }
    let mut out = String::with_capacity(t.len());
    let put = |c: char, out: &mut String| match c {
        'ß' => out.push_str("ss"),
        'æ' => out.push_str("ae"),
        'œ' => out.push_str("oe"),
        'þ' => out.push_str("th"),
        'ø' => out.push('o'),
        'ł' => out.push('l'),
        'đ' | 'ð' => out.push('d'),
        'ı' => out.push('i'),
        'ħ' => out.push('h'),
        'ŧ' => out.push('t'),
        // Arabic and Persian letters written several ways
        'ى' | 'ی' => out.push('ي'),
        'ة' => out.push('ه'),
        'ک' => out.push('ك'),
        'ـ' => {}
        // Greek final sigma
        'ς' => out.push('σ'),
        c if c.is_alphanumeric() => out.push(c),
        // marks that belong to the letter in Indic and South-East Asian scripts
        c if c as u32 >= 0x900 && is_combining_mark(c) => out.push(c),
        _ => {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ')
            }
        }
    };
    for c in t.chars().flat_map(char::to_lowercase) {
        // Japanese as typed on any keyboard: full-width letters and digits as plain ones, full- and half-width
        // katakana as hiragana, voiced marks and the long-vowel bar dropped (が as か, タワー and ﾀﾜｰ as たわ)
        if matches!(c as u32, 0xFF9E | 0xFF9F) {
            continue;
        }
        let c = match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            0x3000 | 0xFF65 => ' ',
            0x30A1..=0x30F6 => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            0xFF66..=0xFF9D => HALFWIDTH_KANA[(c as u32 - 0xFF66) as usize],
            _ => c,
        };
        if c == 'ー' || c == '〒' {
            continue;
        }
        if matches!(c as u32, 0x3041..=0x3096) {
            if let Some(base) = std::iter::once(c).nfd().next() {
                put(base, &mut out);
            }
            continue;
        }
        let c = if c.is_ascii_uppercase() { c.to_ascii_lowercase() } else { c };
        if c.is_ascii() {
            put(c, &mut out);
        } else if (c as u32) < 0x900 {
            // Latin, Greek, Cyrillic, Hebrew, Arabic: decomposed, the accents and vowel points dropped
            for d in std::iter::once(c).nfd() {
                if !is_combining_mark(d) {
                    put(d, &mut out);
                }
            }
        } else {
            put(c, &mut out);
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

// (written, canonical): both sides of a search are rewritten the same way
const ABBR_DE: &[(&str, &str)] = &[
    ("str", "strasse"),
    ("st", "sankt"),
    ("hbf", "hauptbahnhof"),
    ("bhf", "bahnhof"),
    ("pl", "platz"),
    ("dr", "doktor"),
    ("prof", "professor"),
];
const ABBR_EN: &[(&str, &str)] = &[
    ("street", "st"),
    ("saint", "st"),
    ("road", "rd"),
    ("avenue", "ave"),
    ("av", "ave"),
    ("boulevard", "blvd"),
    ("drive", "dr"),
    ("doctor", "dr"),
    ("lane", "ln"),
    ("court", "ct"),
    ("square", "sq"),
    ("highway", "hwy"),
    ("place", "pl"),
    ("mount", "mt"),
    ("station", "stn"),
];
/// English cardinal and intercardinal directional aliases (`n` <-> `north`, `nw` <-> `northwest`, etc.).
/// Expanded at query time rather than folded at index time so existing shards work without rebuilding,
/// `'s` possessives stay separate from `south`, and literal letter streets (`Avenue N`, `E Street`) keep
/// exact priority over `North`/`East`.
pub const DIR_EN: &[(&str, &str)] = &[
    ("n", "north"),
    ("s", "south"),
    ("e", "east"),
    ("w", "west"),
    ("ne", "northeast"),
    ("nw", "northwest"),
    ("se", "southeast"),
    ("sw", "southwest"),
];

pub fn directional_alt(w: &str, langs: u64) -> Option<&'static str> {
    if langs == 0 || w.len() > 14 {
        return None;
    }
    if langs & EN != 0 && w.len() <= 9 {
        for &(short, long) in DIR_EN {
            if w == short {
                return Some(long);
            }
            if w == long {
                return Some(short);
            }
        }
    }
    // Countries where OSM itself mixes abbreviated ("Jl.", "g.") and full ("Jalan", "gatvė") street types:
    // expand bidirectionally at query time so both forms match on existing shards without rebuilding.
    if langs & ID != 0 {
        for &(short, long) in &[("jl", "jalan"), ("jln", "jalan"), ("gg", "gang"), ("lrg", "lorong")] {
            if w == short {
                return Some(long);
            }
            if w == long && short == "jl" {
                return Some("jl");
            }
            if w == long && short != "jln" {
                return Some(short);
            }
        }
    }
    if langs & LT != 0 {
        for &(short, long) in &[("g", "gatve"), ("pr", "prospektas"), ("al", "aleja"), ("pl", "plentas")] {
            if w == short {
                return Some(long);
            }
            if w == long {
                return Some(short);
            }
        }
    }
    None
}
const ABBR_FR: &[(&str, &str)] = &[
    ("avenue", "av"),
    ("boulevard", "bd"),
    ("boul", "bd"),
    ("saint", "st"),
    ("sainte", "ste"),
    ("place", "pl"),
    ("docteur", "dr"),
    ("general", "gal"),
    // Expanded to full OSM form so existing shards work without rebuilding
    ("fg", "faubourg"),
    ("imp", "impasse"),
    ("ch", "chemin"),
    ("rte", "route"),
];
const ABBR_NL: &[(&str, &str)] = &[
    ("str", "straat"),
    ("st", "sint"),
    ("dr", "dokter"),
    // Expanded to full OSM form so existing shards work without rebuilding
    ("ln", "laan"),
    ("pl", "plein"),
    ("gr", "gracht"),
    ("wg", "weg"),
    ("kd", "kade"),
];
const ABBR_ES: &[(&str, &str)] = &[
    ("avenida", "av"),
    ("avda", "av"),
    ("doctor", "dr"),
    ("santa", "sta"),
    // Expanded to full OSM form so existing v3 shards work without rebuilding
    ("cl", "calle"),
    ("cra", "carrera"),
    ("crr", "carrera"),
    ("pza", "plaza"),
    ("plz", "plaza"),
    ("pje", "pasaje"),
    ("psje", "pasaje"),
    ("cam", "camino"),
    ("rbla", "rambla"),
    ("glta", "glorieta"),
    ("ctra", "carretera"),
    ("diag", "diagonal"),
    ("dg", "diagonal"),
    ("transv", "transversal"),
    ("tv", "transversal"),
    ("mz", "manzana"),
    ("urb", "urbanizacion"),
    ("gral", "general"),
    ("pdte", "presidente"),
];
const ABBR_PT: &[(&str, &str)] = &[
    ("avenida", "av"),
    ("doutor", "dr"),
    ("rua", "r"),
    ("santa", "sta"),
    ("tv", "travessa"),
    ("trav", "travessa"),
    ("estr", "estrada"),
    ("al", "alameda"),
    ("pc", "praca"),
    ("pca", "praca"),
    ("lgo", "largo"),
    ("rod", "rodovia"),
];
const ABBR_IT: &[(&str, &str)] = &[
    ("piazza", "pza"),
    ("pzz", "pza"),
    ("santa", "sta"),
    ("dottor", "dr"),
    ("vle", "viale"),
    ("cso", "corso"),
    ("lgo", "largo"),
    ("ple", "piazzale"),
    ("vic", "vicolo"),
    ("str", "strada"),
];
// Expanded strictly to full folded OSM forms so existing shards with `langs = 0` work without rebuilding (#45).
const ABBR_PL: &[(&str, &str)] = &[
    ("ul", "ulica"),
    ("al", "aleja"),
    ("pl", "plac"),
    ("os", "osiedle"),
    ("bulw", "bulwar"),
    ("skw", "skwer"),
    ("wyb", "wybrzeze"),
    ("gen", "generala"),
    ("ks", "ksiedza"),
    ("sw", "swietego"),
];
const ABBR_CS: &[(&str, &str)] = &[
    ("ul", "ulice"),
    ("nam", "namesti"),
    ("tr", "trida"),
    ("nabr", "nabrezi"),
    ("sidl", "sidliste"),
];
const ABBR_SK: &[(&str, &str)] = &[
    ("ul", "ulica"),
    ("nam", "namestie"),
    ("tr", "trieda"),
    ("nabr", "nabrezie"),
    ("sidl", "sidlisko"),
];
const ABBR_RU: &[(&str, &str)] = &[
    ("ул", "улица"),
    ("пер", "переулок"),
    ("пр", "проспект"),
    ("просп", "проспект"),
    ("прт", "проспект"),
    ("наб", "набережная"),
    ("бул", "бульвар"),
    ("бр", "бульвар"),
    ("пл", "площадь"),
    ("ш", "шоссе"),
    ("шос", "шоссе"),
    ("туп", "тупик"),
    ("прд", "проезд"),
    ("прзд", "проезд"),
    ("ал", "аллея"),
    ("кв", "квартал"),
    ("квл", "квартал"),
    ("мкр", "микрораион"),
    ("мкрн", "микрораион"),
];
const ABBR_UK: &[(&str, &str)] = &[
    ("вул", "вулиця"),
    ("ул", "вулиця"),
    ("пров", "провулок"),
    ("пер", "провулок"),
    ("пр", "проспект"),
    ("просп", "проспект"),
    ("наб", "набережна"),
    ("бул", "бульвар"),
    ("пл", "площа"),
    ("ш", "шосе"),
    ("туп", "тупик"),
];
const ABBR_KK: &[(&str, &str)] = &[
    ("көш", "көшесі"),
    ("кош", "көшесі"),
    ("даңғ", "даңғылы"),
    ("данг", "даңғылы"),
    ("орам", "орамы"),
    ("шағ", "шағынауданы"),
    ("тұи", "тұиығы"),
];
const ABBR_TR: &[(&str, &str)] = &[
    ("cad", "caddesi"),
    ("cd", "caddesi"),
    ("sok", "sokak"),
    ("sk", "sokak"),
    ("blv", "bulvari"),
    ("bulv", "bulvari"),
    ("mah", "mahallesi"),
    ("mh", "mahallesi"),
];
const ABBR_BG: &[(&str, &str)] = &[
    ("ул", "улица"),
    ("бул", "булевард"),
    ("пл", "площад"),
];
const ABBR_YU: &[(&str, &str)] = &[
    ("ul", "ulica"),
    ("bul", "bulevar"),
    ("ул", "улица"),
    ("бул", "булевар"),
];
const ABBR_RO: &[(&str, &str)] = &[
    ("str", "strada"),
    ("bd", "bulevardul"),
    ("bvd", "bulevardul"),
    ("blvd", "bulevardul"),
    ("sos", "soseaua"),
    ("cal", "calea"),
    ("al", "aleea"),
    ("pta", "piata"),
    ("intr", "intrarea"),
    ("spl", "splaiul"),
];
const ABBR_HU: &[(&str, &str)] = &[
    ("u", "utca"),
    ("krt", "korut"),
    ("rkp", "rakpart"),
    ("sgt", "sugarut"),
    ("stny", "setany"),
    ("ltp", "lakotelep"),
];
const ABBR_EL: &[(&str, &str)] = &[
    ("λεωφ", "λεωφοροσ"),
    ("πλ", "πλατεια"),
    ("οδ", "οδοσ"),
    ("παρ", "παροδοσ"),
    ("leof", "leoforos"),
];
const ABBR_SV: &[(&str, &str)] = &[
    ("gt", "gatan"),
    ("vg", "vagen"),
    ("pl", "platsen"),
    ("gr", "grand"),
];
const ABBR_NO: &[(&str, &str)] = &[
    ("gt", "gata"),
    ("vn", "veien"),
    ("pl", "plass"),
];
const ABBR_DA: &[(&str, &str)] = &[
    ("gd", "gade"),
    ("blvd", "boulevard"),
    ("pl", "plads"),
];
const ABBR_FI: &[(&str, &str)] = &[
    ("kt", "katu"),
    ("pk", "polku"),
    ("kj", "kuja"),
    ("rn", "ranta"),
];
const ABBR_LT: &[(&str, &str)] = &[
    ("aik", "aikste"),
    ("skg", "skersgatvis"),
];
const ABBR_LV: &[(&str, &str)] = &[
    ("iel", "iela"),
    ("bulv", "bulvaris"),
    ("pr", "prospekts"),
    ("gat", "gatve"),
    ("lauk", "laukums"),
    ("al", "aleja"),
];
const ABBR_ET: &[(&str, &str)] = &[
    ("tn", "tanav"),
    ("mnt", "maantee"),
    ("pst", "puiestee"),
    ("pl", "plats"),
];
const ABBR_ID: &[(&str, &str)] = &[
    ("psn", "persiaran"),
    ("lbh", "lebuh"),
    ("lbr", "lebuhraya"),
    ("kp", "kampung"),
    ("kg", "kampung"),
];
const ABBR_VI: &[(&str, &str)] = &[("dg", "duong")];
const ABBR_AR: &[(&str, &str)] = &[("ش", "شارع"), ("ط", "طريق")];
const ABBR_HE: &[(&str, &str)] = &[("רח", "רחוב"), ("שד", "שדרות"), ("דר", "דרך"), ("ככר", "כיכר")];
const ABBR_UZ: &[(&str, &str)] = &[
    ("koch", "kochasi"),
    ("kuch", "kochasi"),
    ("кўч", "кўчаси"),
    ("куч", "кўчаси"),
];
const ABBR_AZ: &[(&str, &str)] = &[
    ("kuc", "kucesi"),
    ("pr", "prospekti"),
    ("dong", "dongesi"),
    ("meyd", "meydani"),
];
const ABBR_IS: &[(&str, &str)] = &[("gt", "gata"), ("br", "braut"), ("vg", "vegur")];
const ABBR_SQ: &[(&str, &str)] = &[("rr", "rruga"), ("blv", "bulevardi"), ("sh", "sheshi")];
const ABBR_KA: &[(&str, &str)] = &[("ქ", "ქუჩა"), ("გამზ", "გამზირი"), ("ჩიხ", "ჩიხი"), ("შეს", "შესახვევი")];
const ABBR_HY: &[(&str, &str)] = &[("փ", "փողոց"), ("պ", "պողոտա"), ("պող", "պողոտա"), ("նրբ", "նրբանցք")];
const ABBR_FA: &[(&str, &str)] = &[("خ", "خيابان"), ("ك", "كوچه"), ("بلوار", "بلوار"), ("ميدان", "ميدان")];
const ABBR_TH: &[(&str, &str)] = &[("ถ", "ถนน"), ("ซ", "ซอย")];
const ABBR_KO: &[(&str, &str)] = &[];
const ABBR_TL: &[(&str, &str)] = &[("brgy", "barangay"), ("bgy", "barangay"), ("subd", "subdivision")];

const ABBR_TABLES: [&[(&str, &str)]; 40] = [
    ABBR_DE, ABBR_EN, ABBR_FR, ABBR_NL, ABBR_ES, ABBR_PT, ABBR_IT, ABBR_PL, ABBR_CS, ABBR_SK, ABBR_RU, ABBR_UK, ABBR_KK, ABBR_TR, ABBR_BG,
    ABBR_YU, ABBR_RO, ABBR_HU, ABBR_EL, ABBR_SV, ABBR_NO, ABBR_DA, ABBR_FI, ABBR_LT, ABBR_LV, ABBR_ET, ABBR_ID, ABBR_VI, ABBR_AR, ABBR_HE,
    ABBR_UZ, ABBR_AZ, ABBR_IS, ABBR_SQ, ABBR_KA, ABBR_HY, ABBR_FA, ABBR_TH, ABBR_KO, ABBR_TL,
];

/// Calls `f` for each abbreviation table enabled in `langs` in O(popcount(langs)) steps.
#[inline(always)]
fn for_each_abbr_table(mut langs: u64, mut f: impl FnMut(&'static [(&'static str, &'static str)]) -> bool) {
    while langs != 0 {
        let idx = langs.trailing_zeros() as usize;
        langs &= langs - 1;
        if let Some(&t) = ABBR_TABLES.get(idx) {
            if !f(t) {
                return;
            }
        }
    }
}

/// "oe" written for "ö": both sides the same way, so Schoenbrunn, Schönbrunn and Schonbrunn are one word.
fn umlaut(w: &str) -> String {
    if !(w.contains("ae") || w.contains("oe") || w.contains("ue")) {
        return w.to_string();
    }
    w.replace("ae", "a").replace("oe", "o").replace("ue", "u")
}

/// A folded word as the index keeps it.
pub fn canon(w: &str, langs: u64) -> String {
    canon_inner(w, langs, true)
}

/// Canonicalizes `w` for `langs`. When `expand_short` is false, short->long abbreviation rules (`from.len() < to.len()`,
/// e.g. `ch -> chemin`, `str -> strasse`, `ul -> ulica`) are skipped so a live autocomplete prefix at the end of a
/// query keeps matching literal words (`7000 Ch` -> `Chur`, `01067 Dr` -> `Dresden`), while long->short canonical
/// forms (`avenue -> av`, `street -> st`) and German umlaut folding still apply.
fn canon_inner(w: &str, langs: u64, expand_short: bool) -> String {
    if langs != 0 {
        let mut hit: Option<&'static str> = None;
        for_each_abbr_table(langs, |t| {
            if let Some(&(from, to)) = t.iter().find(|(from, _)| *from == w) {
                if expand_short || from.len() >= to.len() {
                    hit = Some(to);
                }
                return false;
            }
            true
        });
        if let Some(to) = hit {
            return if langs & DE != 0 { umlaut(to) } else { to.to_string() };
        }
        if langs & DE != 0 {
            // "Hauptstr" is "Hauptstraße"
            if w.len() > 5 && w.ends_with("str") {
                return umlaut(&format!("{w}asse"));
            }
            return umlaut(w);
        }
    }
    w.to_string()
}

/// If `w` is a short->long abbreviation (`from.len() < to.len()`, e.g. `hbf -> hauptbahnhof`, `ch -> chemin`,
/// `str -> strasse`) in `langs`, returns its canonical expanded form. Used on live prefix tokens so abbreviations
/// remain searchable alongside literal prefix matches.
pub fn short_abbr_expansion(w: &str, langs: u64) -> Option<String> {
    if langs == 0 || w.len() > 12 {
        return None;
    }
    let mut hit: Option<&'static str> = None;
    for_each_abbr_table(langs, |t| {
        if let Some(&(from, to)) = t.iter().find(|(from, _)| *from == w) {
            if from.len() < to.len() {
                hit = Some(to);
            }
            return false;
        }
        true
    });
    hit.map(|to| if langs & DE != 0 { umlaut(to) } else { to.to_string() })
}

/// While a word is still being typed: the canonical words whose written form it begins ("stree" begins
/// "street", which the index keeps as "st").
pub fn prefix_alts(w: &str, langs: u64) -> Vec<&'static str> {
    let mut out = Vec::new();
    if langs == 0 || w.len() < 2 {
        return out;
    }
    for_each_abbr_table(langs, |t| {
        for (from, to) in t {
            if from.len() > w.len() && from.starts_with(w) && !to.starts_with(w) && !out.contains(to) {
                out.push(*to);
            }
        }
        true
    });
    if langs & EN != 0 {
        for &(short, long) in DIR_EN {
            if long.len() > w.len() && long.starts_with(w) && !short.starts_with(w) && !out.contains(&short) {
                out.push(short);
            }
        }
    }
    out
}

/// Rewrites standalone Cyrillic hyphenated street abbreviations (`пр-т`, `б-р`, `пр-д`) before `fold`
/// splits on `-`, so no stray 1-letter suffix token (`т`, `р`, `д`) is left behind.
fn normalize_cyrillic_hyphen_abbr(t: &str) -> String {
    let mut out = String::with_capacity(t.len() + 16);
    for (i, part) in t.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let clean = part.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
        let lower = clean.to_lowercase();
        let repl = match lower.as_str() {
            "пр-т" => Some("проспект"),
            "б-р" => Some("бульвар"),
            "пр-д" => Some("проезд"),
            _ => None,
        };
        if let Some(r) = repl {
            out.push_str(r);
        } else {
            out.push_str(part);
        }
    }
    out
}

/// The words of a name or a query, in the index's form.
pub fn words(t: &str, langs: u64) -> Vec<String> {
    words_query(t, langs, false)
}

/// Like `words`, optionally keeping the last word unexpanded across short->long abbreviation rules
/// (`preserve_last_short`) so live autocomplete prefixes (`7000 Ch` -> `Chur`) are not rewritten into street types.
pub fn words_query(t: &str, langs: u64, preserve_last_short: bool) -> Vec<String> {
    // (full-width digits, dashes between digits, and Japanese block numbers written in kanji)
    let folded = if t.is_ascii() {
        fold(t)
    } else if langs & (RU | UK | KK | BG) != 0 && t.contains('-') {
        fold(&normalize_numbers(&normalize_cyrillic_hyphen_abbr(t)))
    } else {
        fold(&normalize_numbers(t))
    };
    let mut out = Vec::new();
    let mut parts = folded.split(' ').filter(|w| !w.is_empty()).peekable();
    while let Some(w) = parts.next() {
        let expand_short = !(preserve_last_short && parts.peek().is_none());
        if w.is_ascii() || !w.chars().any(is_ngram_script) {
            out.push(canon_inner(w, langs, expand_short));
            continue;
        }
        // runs of a script without spaces become overlapping pairs; the rest stay words
        let chars: Vec<char> = w.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let ng = is_ngram_script(chars[i]) || (chars[i] as u32 >= 0x900 && is_combining_mark(chars[i]));
            let mut j = i;
            while j < chars.len() && (is_ngram_script(chars[j]) || (chars[j] as u32 >= 0x900 && is_combining_mark(chars[j]))) == ng {
                j += 1;
            }
            let run = &chars[i..j];
            if !ng {
                let run_expand = expand_short || j < chars.len();
                out.push(canon_inner(&run.iter().collect::<String>(), langs, run_expand));
            } else if run.len() == 1 {
                if langs & TH != 0 && expand_short {
                    match run[0] {
                        'ถ' => {
                            out.push("ถน".to_string());
                            out.push("นน".to_string());
                        }
                        'ซ' => {
                            out.push("ซอ".to_string());
                            out.push("อย".to_string());
                        }
                        c => out.push(c.to_string()),
                    }
                } else {
                    out.push(run[0].to_string());
                }
            } else {
                for p in run.windows(2) {
                    out.push(p.iter().collect());
                }
            }
            i = j;
        }
    }
    out
}

/// A query as the search reads it: the text, and the house numbers apart from it.
#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    /// the query without its house numbers: its words, and numbers that are part of a name (`266` in `国道266号`,
    /// `101` in `US-101`), are all required
    pub text: String,
    /// house numbers as normalised for the index (`norm_num`), and how many digits lead
    pub nums: Vec<(String, usize)>,
    /// byte offset in `text` where the first `,` segment ended, when the query contained a comma
    pub comma_at: Option<usize>,
}

const KANJI_DIGITS: &str = "〇一二三四五六七八九";

/// Kanji numerals up to 99 written as digits ("二十三" as "23"); None when `t` is not such a numeral.
fn kanji_number(t: &[char]) -> Option<u32> {
    let d = |c: char| KANJI_DIGITS.chars().position(|k| k == c).map(|v| v as u32);
    match t {
        [a] => d(*a).or((*a == '十').then_some(10)),
        ['十', b] => d(*b).map(|v| 10 + v),
        [a, '十'] => d(*a).map(|v| v * 10),
        [a, '十', b] => Some(d(*a)? * 10 + d(*b)?),
        _ => None,
    }
}

/// Numbers as people type them anywhere: full-width digits and letters as plain ones, the dashes between digits
/// as `-`; Japanese block numbers in their written forms (`三丁目` as `3丁目`, `604番3号` and `604番地3` as `604-3`).
pub fn normalize_numbers(q: &str) -> String {
    if q.is_ascii() {
        return q.to_string();
    }
    let mut chars: Vec<char> = q
        .chars()
        .map(|c| match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect();
    // kanji numerals before 丁目, 番地, 番 or 号
    let mut i = 0;
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    while i < chars.len() {
        let j = (i..chars.len()).find(|&k| !(KANJI_DIGITS.contains(chars[k]) || chars[k] == '十')).unwrap_or(chars.len());
        if j > i && j - i <= 3 && j < chars.len() && matches!(chars[j], '丁' | '番' | '号') {
            if let Some(n) = kanji_number(&chars[i..j]) {
                out.extend(n.to_string().chars());
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    chars = out;
    let digit = |c: Option<&char>| c.is_some_and(|c| c.is_ascii_digit());
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev = out.last();
        // a dash of any kind between digits
        if matches!(c, '−' | '‐' | '‑' | '‒' | '–' | '—' | 'ー' | '―' | '－' | 'ｰ') && digit(prev) && digit(chars.get(i + 1)) {
            out.push('-');
            i += 1;
            continue;
        }
        // 番地 or 番 between digits
        if c == '番' && digit(prev) {
            let skip = if chars.get(i + 1) == Some(&'地') { 2 } else { 1 };
            if digit(chars.get(i + skip)) {
                out.push('-');
                i += skip;
                continue;
            }
            if chars.get(i + skip).is_none_or(|c| c.is_whitespace() || *c == ',') {
                // (the block alone: "604番地")
                i += skip;
                continue;
            }
        }
        // 号 closing a block and house ("604-3号")
        if c == '号' && digit(prev) {
            let tail: String = out.iter().rev().take_while(|c| c.is_ascii_digit() || **c == '-').collect();
            if tail.contains('-') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out.into_iter().collect()
}

/// A UK postcode at a token: the outward code (`G2`, `SW1A`, `CA14`, `W1D`) with the inward code (`2ND`) in the
/// next token or in the same one. Returns the postcode as `norm_num` gives it, and whether it took the next token.
fn uk_postcode(t: &str, next: Option<&str>) -> Option<(String, bool)> {
    fn outward(s: &[u8]) -> bool {
        let letters = s.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        (1..=2).contains(&letters)
            && s.len() > letters
            && s[letters].is_ascii_digit()
            && s.len() <= letters + 2
            && s[letters + 1..].iter().all(|b| b.is_ascii_alphanumeric())
    }
    fn inward(s: &[u8]) -> bool {
        s.len() == 3 && s[0].is_ascii_digit() && s[1].is_ascii_alphabetic() && s[2].is_ascii_alphabetic()
    }
    let b = t.as_bytes();
    if !t.is_ascii() {
        return None;
    }
    if outward(b) {
        if let Some(n) = next.filter(|n| n.is_ascii() && inward(n.as_bytes())) {
            return Some((crate::build::norm_num(&format!("{t}{n}")), true));
        }
        return None;
    }
    if b.len() >= 5 && b.len() <= 7 && outward(&b[..b.len() - 3]) && inward(&b[b.len() - 3..]) {
        return Some((crate::build::norm_num(t), false));
    }
    None
}

/// A Dutch postcode (`3521 CB` or `3521CB`): four digits (`1000`..=`9999`) followed by two ASCII letters
/// (excluding PostNL's unused `SA`, `SD`, `SS`). Gated to NL shards by `parse_for` so four-digit postcodes or
/// house numbers followed by two-letter words (`3100 St Pölten`, `1010 Am Graben`, `1234 NE Main St`) in other
/// countries are never eaten.
fn nl_postcode(t: &str, raw_next: Option<&str>) -> Option<(String, bool)> {
    fn valid_pair(p: &[u8]) -> bool {
        p.len() == 2
            && p[0].is_ascii_alphabetic()
            && p[1].is_ascii_alphabetic()
            && !matches!(
                (p[0].to_ascii_lowercase(), p[1].to_ascii_lowercase()),
                (b's', b'a') | (b's', b'd') | (b's', b's')
            )
    }
    let b = t.as_bytes();
    if !t.is_ascii() || b.len() < 4 || !matches!(b[0], b'1'..=b'9') || !b[1..4].iter().all(u8::is_ascii_digit) {
        return None;
    }
    if b.len() == 6 && valid_pair(&b[4..6]) {
        return Some((crate::build::norm_num(t), false));
    }
    if b.len() == 4 {
        if let Some(rn) = raw_next {
            let clean = rn.trim_end_matches([',', ';']);
            if clean.is_ascii() && valid_pair(clean.as_bytes()) {
                return Some((crate::build::norm_num(&format!("{t}{clean}")), true));
            }
        }
    }
    None
}

/// Country-specific postcode parsing mode passed to `parse_for`.
/// Unambiguous global shapes (UK `EC3R 7LP`, CA `K1A 0B1`, PT `1000-001`, BR `01310-100`) are always parsed;
/// shapes that could collide with house numbers or words in other countries are gated by shard country.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PostcodeMode {
    #[default]
    Default,
    /// Netherlands (`3521 CB` / `3521CB`)
    Nl,
    /// Ireland Eircode (`D02 X285` / `D02X285`)
    Ie,
    /// Poland (`31-019`)
    Pl,
    /// Czechia, Slovakia, Sweden (`110 00`, `811 01`, `111 22`)
    Spaced5,
}

impl PostcodeMode {
    pub const COUNT: usize = 5;

    #[inline]
    pub fn from_cc(cc: &str) -> Self {
        match cc {
            "nl" => Self::Nl,
            "ie" => Self::Ie,
            "pl" => Self::Pl,
            "cz" | "sk" | "se" => Self::Spaced5,
            _ => Self::Default,
        }
    }
}

/// A Canadian postal code (`K1A 0B1` or `K1A0B1`, format `A1A 1A1`). Unambiguous globally.
fn ca_postcode(t: &str, next: Option<&str>) -> Option<(String, bool)> {
    fn valid_letter(b: u8) -> bool {
        b.is_ascii_alphabetic()
            && !matches!(b.to_ascii_lowercase(), b'd' | b'f' | b'i' | b'o' | b'q' | b'u')
    }
    fn fsa(s: &[u8]) -> bool {
        s.len() == 3
            && valid_letter(s[0])
            && !matches!(s[0].to_ascii_lowercase(), b'w' | b'z')
            && s[1].is_ascii_digit()
            && valid_letter(s[2])
    }
    fn ldu(s: &[u8]) -> bool {
        s.len() == 3 && s[0].is_ascii_digit() && valid_letter(s[1]) && s[2].is_ascii_digit()
    }
    let b = t.as_bytes();
    if !t.is_ascii() {
        return None;
    }
    if fsa(b) {
        if let Some(n) = next.filter(|n| n.is_ascii() && ldu(n.as_bytes())) {
            return Some((crate::build::norm_num(&format!("{t}{n}")), true));
        }
        return None;
    }
    if b.len() == 6 && fsa(&b[..3]) && ldu(&b[3..6]) {
        return Some((crate::build::norm_num(t), false));
    }
    None
}

/// An Irish Eircode (`D02 X285`, `D6W H522`, or `D02X285`). Gated to IE shards.
fn ie_postcode(t: &str, raw_next: Option<&str>) -> Option<(String, bool)> {
    fn routing_key(s: &[u8]) -> bool {
        s.len() == 3
            && s[0].is_ascii_alphabetic()
            && s[1].is_ascii_digit()
            && (s[2].is_ascii_digit()
                || (s[0].eq_ignore_ascii_case(&b'd') && s[1] == b'6' && s[2].eq_ignore_ascii_case(&b'w')))
    }
    fn eircode_char(b: u8) -> bool {
        b.is_ascii_digit()
            || matches!(
                b.to_ascii_lowercase(),
                b'a' | b'c' | b'd' | b'e' | b'f' | b'h' | b'k' | b'n' | b'p' | b'r' | b't' | b'v' | b'w' | b'x' | b'y'
            )
    }
    let b = t.as_bytes();
    if !t.is_ascii() {
        return None;
    }
    if b.len() == 7 && routing_key(&b[..3]) && b[3..7].iter().all(|&c| eircode_char(c)) {
        return Some((crate::build::norm_num(t), false));
    }
    if routing_key(b) {
        if let Some(rn) = raw_next {
            let clean = rn.trim_end_matches([',', ';']);
            let nb = clean.as_bytes();
            if clean.is_ascii()
                && nb.len() == 4
                && nb.iter().all(|&c| eircode_char(c))
                && nb.iter().any(u8::is_ascii_digit)
            {
                return Some((crate::build::norm_num(&format!("{t}{clean}")), true));
            }
        }
    }
    None
}

/// Hyphenated numeric postcodes: Brazil (`01310-100`), Portugal (`1000-001`), and (when `pl` is true) Poland (`31-019`).
fn hyphen_postcode(t: &str, pl: bool) -> Option<String> {
    if !t.is_ascii() {
        return None;
    }
    let b = t.as_bytes();
    let is_br = b.len() == 9 && b[5] == b'-' && b[..5].iter().all(u8::is_ascii_digit) && b[6..].iter().all(u8::is_ascii_digit);
    let is_pt = b.len() == 8 && b[4] == b'-' && b[..4].iter().all(u8::is_ascii_digit) && b[5..].iter().all(u8::is_ascii_digit);
    let is_pl = pl && b.len() == 6 && b[2] == b'-' && b[..2].iter().all(u8::is_ascii_digit) && b[3..].iter().all(u8::is_ascii_digit);
    (is_br || is_pt || is_pl).then(|| crate::build::norm_num(t))
}

/// Spaced 5-digit postcodes (`110 00`, `811 01`, `111 22`) used in CZ, SK and SE. Gated to those shards.
fn spaced5_postcode(t: &str, raw_next: Option<&str>) -> Option<(String, bool)> {
    let b = t.as_bytes();
    if !t.is_ascii() || b.len() != 3 || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if let Some(rn) = raw_next {
        let clean = rn.trim_end_matches([',', ';']);
        let nb = clean.as_bytes();
        if clean.is_ascii() && nb.len() == 2 && nb.iter().all(u8::is_ascii_digit) {
            return Some((format!("{t}{clean}"), true));
        }
    }
    None
}

/// Splits a query into its text and its house numbers. A house number stands alone (`12`, `12a`, `12 a`, `4/2`,
/// `12-14`) or closes a run of Chinese or Japanese characters (`丸の内1-9-1`); a number inside a word or a name
/// stays text.
pub fn parse(q: &str) -> Parsed {
    parse_for(q, PostcodeMode::Default)
}

/// Strips an attached house-number prefix (`N°681`, `Nº681`, `Nr.12`, `No.12`) and returns the number tail.
fn strip_num_prefix(raw: &str) -> Option<&str> {
    let b = raw.as_bytes();
    if b.len() < 3 || !matches!(b[0], b'n' | b'N') {
        return None;
    }
    let rest = if let Some(r) = raw[1..].strip_prefix('°').or_else(|| raw[1..].strip_prefix('º')) {
        r
    } else if matches!(b[1], b'r' | b'R' | b'o' | b'O') && b.get(2) == Some(&b'.') {
        &raw[3..]
    } else {
        return None;
    };
    let rest = rest.trim_matches(|c: char| !c.is_alphanumeric());
    rest.starts_with(|c: char| c.is_ascii_digit()).then_some(rest)
}

/// Strips an unambiguous trailing comma-separated country abbreviation (`", UK"`, `", USA"`, `", UAE"` and dotted
/// variants) and returns the remaining query text together with its ISO-3166-1 alpha-2 country code.
/// Only matches when non-empty alphanumeric text precedes the comma, so bare queries (`"UK"`, `"HSBC UK"`) stay untouched.
pub fn strip_country_qualifier(q: &str) -> Option<(&str, &'static str)> {
    let comma = q.rfind(',')?;
    let before = q[..comma].trim();
    if before.is_empty() || !before.chars().any(char::is_alphanumeric) {
        return None;
    }
    let after = q[comma + 1..].trim();
    if after.len() < 2 || after.len() > 6 || !after.is_ascii() {
        return None;
    }
    let mut compact = [0u8; 6];
    let mut n = 0usize;
    for b in after.bytes() {
        if b == b'.' {
            continue;
        }
        if !b.is_ascii_alphabetic() || n >= compact.len() {
            return None;
        }
        compact[n] = b.to_ascii_lowercase();
        n += 1;
    }
    let cc = match &compact[..n] {
        b"uk" => "gb",
        b"usa" => "us",
        b"uae" => "ae",
        _ => return None,
    };
    Some((before, cc))
}

/// Standalone house-number prefix (`N° 681`, `Nº 681`, `Nr. 12`, `No. 12`) immediately before a number token.
fn is_standalone_num_prefix(raw: &str, seg_has_text: bool) -> bool {
    let clean = raw.trim_end_matches([',', ';']);
    clean.eq_ignore_ascii_case("n°")
        || clean.eq_ignore_ascii_case("nº")
        || clean.eq_ignore_ascii_case("nr.")
        || clean.eq_ignore_ascii_case("nr")
        || clean.eq_ignore_ascii_case("no.")
        || (seg_has_text && clean.eq_ignore_ascii_case("no"))
}

/// Apartment / unit designator (`Depto 503`, `Apt 4`, `Top 5`, `Stiege 2`, `Tür 12`, `Whg 4`, `Suite 200`,
/// `Unit 5`, `Piso 3`, `Of 204`) stripped only after a house number was already seen in the query.
fn is_unit_label(t: &str) -> bool {
    t.eq_ignore_ascii_case("depto")
        || t.eq_ignore_ascii_case("dpto")
        || t.eq_ignore_ascii_case("dept")
        || t.eq_ignore_ascii_case("apt")
        || t.eq_ignore_ascii_case("apto")
        || t.eq_ignore_ascii_case("suite")
        || t.eq_ignore_ascii_case("unit")
        || t.eq_ignore_ascii_case("top")
        || t.eq_ignore_ascii_case("stiege")
        || t.eq_ignore_ascii_case("tuer")
        || t == "tür"
        || t == "Tür"
        || t == "TÜR"
        || t.eq_ignore_ascii_case("whg")
        || t.eq_ignore_ascii_case("wohnung")
        || t.eq_ignore_ascii_case("piso")
        || t.eq_ignore_ascii_case("of")
        || t.eq_ignore_ascii_case("oficina")
}

/// Like `parse`, with country-specific postcode merging enabled according to `mode`
/// (e.g. NL `3521 CB`, IE `D02 X285`, PL `31-019`, CZ/SK/SE `110 00`).
pub fn parse_for(q: &str, mode: PostcodeMode) -> Parsed {
    let owned;
    let q = if q.is_ascii() {
        q
    } else {
        owned = normalize_numbers(q);
        &owned
    };
    let mut out = Parsed::default();
    for raw_seg in q.split_inclusive([',', ';']) {
        let ends_comma = raw_seg.ends_with(',');
        let seg = raw_seg.trim_end_matches([',', ';']);
        let tokens: Vec<&str> = seg.split_whitespace().collect();
        let mut attach_letter = false;
        let mut seg_has_text = false;
        let mut skip_next = false;
        for (idx, &raw) in tokens.iter().enumerate() {
            if skip_next {
                skip_next = false;
                continue;
            }
            let t = raw.trim_matches(|c: char| !c.is_alphanumeric());
            if t.is_empty() {
                attach_letter = false;
                continue;
            }
            // A UK postcode ("G2 2ND", "SW1A 2AA", "G22ND") is a postcode, not a word: its outward code starts
            // with a letter, and as a word it is in no entry, so no address that holds it would match.
            let raw_next = tokens.get(idx + 1).copied();
            let next = raw_next.map(|n| n.trim_matches(|c: char| !c.is_alphanumeric()));
            if let Some(pc) = uk_postcode(t, next).or_else(|| ca_postcode(t, next)) {
                skip_next = pc.1;
                out.nums.push((pc.0, 0));
                attach_letter = false;
                continue;
            }
            if let Some(pc) = hyphen_postcode(t, mode == PostcodeMode::Pl) {
                out.nums.push((pc, 0));
                attach_letter = false;
                continue;
            }
            match mode {
                PostcodeMode::Nl => {
                    if let Some(pc) = nl_postcode(t, raw_next) {
                        skip_next = pc.1;
                        out.nums.push((pc.0, 0));
                        attach_letter = false;
                        continue;
                    }
                }
                PostcodeMode::Ie => {
                    if let Some(pc) = ie_postcode(t, raw_next) {
                        skip_next = pc.1;
                        out.nums.push((pc.0, 0));
                        attach_letter = false;
                        continue;
                    }
                }
                PostcodeMode::Spaced5 => {
                    if let Some(pc) = spaced5_postcode(t, raw_next) {
                        skip_next = pc.1;
                        out.nums.push((pc.0, 0));
                        attach_letter = false;
                        continue;
                    }
                }
                PostcodeMode::Default | PostcodeMode::Pl => {}
            }
            if attach_letter && raw.len() == 1 && raw.as_bytes()[0].is_ascii_alphabetic() {
                let is_dir = matches!(raw.as_bytes()[0].to_ascii_lowercase(), b'n' | b's' | b'e' | b'w');
                let alpha_after = if is_dir {
                    tokens[idx + 1..]
                        .iter()
                        .map(|s| s.trim_matches(|c: char| !c.is_alphanumeric()))
                        .take_while(|s| !s.is_empty() && s.chars().next().is_some_and(char::is_alphabetic))
                        .count()
                } else {
                    0
                };
                // Keep cardinal directionals (N/S/E/W) separate when followed by street words ("350 N State St",
                // "Salt Lake City, 350 N State St"), while preserving European house-number suffixes ("12 e",
                // "12 e, Wien", "Hauptstraße 12 e Wien", "12 A Hauptstraße").
                let directional_prefix = is_dir && ((!seg_has_text && alpha_after >= 1) || alpha_after >= 2);
                if !directional_prefix {
                    if let Some((num, _)) = out.nums.last_mut() {
                        num.push(raw.as_bytes()[0].to_ascii_lowercase() as char);
                    }
                    attach_letter = false;
                    continue;
                }
            }
            attach_letter = false;
            // Standalone house-number prefix before a digit token ("N° 681", "Nr. 12", "No. 12")
            if is_standalone_num_prefix(raw, seg_has_text)
                && next.is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
            {
                continue;
            }
            // Trailing apartment / unit designator + number after a house number ("DEPTO 503", "Top 5", "Apt 4")
            if !out.nums.is_empty()
                && is_unit_label(t)
                && next.is_some_and(|n| {
                    n.starts_with(|c: char| c.is_ascii_digit()) && n.bytes().take_while(u8::is_ascii_digit).count() <= 4
                })
            {
                skip_next = true;
                continue;
            }
            // Attached house-number prefix ("N°681", "Nº681", "Nr.12", "No.12")
            let num_tok = strip_num_prefix(raw).or_else(|| t.starts_with(|c: char| c.is_ascii_digit()).then_some(t));
            if let Some(ntok) = num_tok {
                let lead = ntok.bytes().take_while(u8::is_ascii_digit).count();
                let norm = crate::build::norm_num(ntok);
                // Attach a following single ASCII letter ("12 a" -> "12a") when the token ends with a digit
                // and is not a standalone postcode before any street or place text.
                let trailing_digit = norm.bytes().last().is_some_and(|b| b.is_ascii_digit());
                let postcode_like = lead >= 5 || (lead == 4 && out.text.is_empty());
                attach_letter = trailing_digit && !postcode_like;
                out.nums.push((norm, lead));
                // (a word after a dash stays text: "3-chome")
                for part in ntok.split(['-', '/', '.']).skip(1) {
                    if part.chars().count() >= 2 && part.chars().all(char::is_alphabetic) {
                        out.text.push_str(part);
                        out.text.push(' ');
                        seg_has_text = true;
                        attach_letter = false;
                    }
                }
                continue;
            }
            // Missing space after abbreviation dot before house number ("Giesbergstr.27", "Hauptstr.12a")
            if let Some((left, right)) = t.rsplit_once('.') {
                let lead = right.bytes().take_while(u8::is_ascii_digit).count();
                if left.len() >= 3
                    && left.chars().last().is_some_and(char::is_alphabetic)
                    && (1..=4).contains(&lead)
                    && right.len() - lead <= 2
                    && right[lead..].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    out.text.push_str(left);
                    out.text.push(' ');
                    out.nums.push((crate::build::norm_num(right), lead));
                    seg_has_text = true;
                    continue;
                }
            }
            // a number at the end of a run of characters without spaces: digits, then dashes and digits
            if !t.is_ascii() && t.as_bytes().last().is_some_and(u8::is_ascii_digit) {
                let cs: Vec<(usize, char)> = t.char_indices().collect();
                let mut k = cs.len();
                while k > 0 && (cs[k - 1].1.is_ascii_digit() || (cs[k - 1].1 == '-' && k < cs.len() && cs[k].1.is_ascii_digit())) {
                    k -= 1;
                }
                if k > 0 && k < cs.len() && cs[k].1.is_ascii_digit() && is_ngram_script(cs[k - 1].1) {
                    let num = &t[cs[k].0..];
                    let lead = num.bytes().take_while(u8::is_ascii_digit).count();
                    out.nums.push((crate::build::norm_num(num), lead));
                    out.text.push_str(&t[..cs[k].0]);
                    out.text.push(' ');
                    seg_has_text = true;
                    continue;
                }
            }
            out.text.push_str(raw);
            out.text.push(' ');
            seg_has_text = true;
        }
        if ends_comma && out.comma_at.is_none() {
            out.comma_at = Some(out.text.len());
        }
    }
    if out.text.ends_with(' ') {
        out.text.pop();
    }
    if let Some(at) = out.comma_at.as_mut() {
        *at = (*at).min(out.text.len());
    }
    out
}

/// Cyrillic and Greek words in Latin letters, as people type them on a Latin keyboard. None when the word has
/// no such letters.
pub fn translit(w: &str) -> Option<String> {
    if w.is_ascii() {
        return None;
    }
    let mut out = String::with_capacity(w.len());
    let mut any = false;
    let mut chars = w.chars().peekable();
    while let Some(c) = chars.next() {
        // Greek pairs that are one sound
        let pair = match (c, chars.peek().copied()) {
            ('ο', Some('υ')) => Some("ou"),
            ('α', Some('υ')) => Some("av"),
            ('ε', Some('υ')) => Some("ev"),
            ('γ', Some('γ')) => Some("ng"),
            ('μ', Some('π')) => Some("b"),
            _ => None,
        };
        if let Some(p) = pair {
            chars.next();
            any = true;
            out.push_str(p);
            continue;
        }
        let t = match c {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' => "e",
            'ж' => "zh",
            'з' => "z",
            'и' => "i",
            'й' => "i",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "kh",
            'ц' => "ts",
            'ч' => "ch",
            'ш' => "sh",
            'щ' => "shch",
            'ъ' => "",
            'ы' => "y",
            'ь' => "",
            'э' => "e",
            'ю' => "yu",
            'я' => "ya",
            'і' => "i",
            'ї' => "i",
            'є' => "ye",
            'ґ' => "g",
            'ў' => "u",
            'ј' => "j",
            'љ' => "lj",
            'њ' => "nj",
            'ћ' => "c",
            'ђ' => "dj",
            'џ' => "dz",
            'ѕ' => "dz",
            'ќ' => "k",
            'ѓ' => "g",
            'ә' => "a",
            'ғ' => "g",
            'қ' => "k",
            'ң' => "n",
            'ө' => "o",
            'ұ' => "u",
            'ү' => "u",
            'һ' => "h",
            'α' => "a",
            'β' => "v",
            'γ' => "g",
            'δ' => "d",
            'ε' => "e",
            'ζ' => "z",
            'η' => "i",
            'θ' => "th",
            'ι' => "i",
            'κ' => "k",
            'λ' => "l",
            'μ' => "m",
            'ν' => "n",
            'ξ' => "x",
            'ο' => "o",
            'π' => "p",
            'ρ' => "r",
            'σ' => "s",
            'τ' => "t",
            'υ' => "y",
            'φ' => "f",
            'χ' => "ch",
            'ψ' => "ps",
            'ω' => "o",
            _ => {
                out.push(c);
                continue;
            }
        };
        any = true;
        out.push_str(t);
    }
    if any && !out.is_empty() {
        Some(out)
    } else {
        None
    }
}

/// Kölner Phonetik (Postel 1969): German sounds as digits, so "Thalia" and "Dalia" are the same code.
pub fn koeln(word: &str) -> String {
    let s: Vec<u8> = word.bytes().filter(u8::is_ascii_lowercase).collect();
    let mut out: Vec<u8> = Vec::with_capacity(s.len() + 2);
    for i in 0..s.len() {
        let c = s[i];
        let p = if i > 0 { s[i - 1] } else { 0 };
        let n = if i + 1 < s.len() { s[i + 1] } else { 0 };
        let has = |set: &[u8], x: u8| x != 0 && set.contains(&x);
        match c {
            b'a' | b'e' | b'i' | b'j' | b'o' | b'u' | b'y' => out.push(b'0'),
            b'h' => {}
            b'b' => out.push(b'1'),
            b'p' => out.push(if n == b'h' { b'3' } else { b'1' }),
            b'd' | b't' => out.push(if has(b"csz", n) { b'8' } else { b'2' }),
            b'f' | b'v' | b'w' => out.push(b'3'),
            b'g' | b'k' | b'q' => out.push(b'4'),
            b'c' => out.push(if i == 0 {
                if has(b"ahkloqrux", n) {
                    b'4'
                } else {
                    b'8'
                }
            } else if has(b"sz", p) {
                b'8'
            } else if has(b"ahkoqux", n) {
                b'4'
            } else {
                b'8'
            }),
            b'x' => {
                if has(b"ckq", p) {
                    out.push(b'8')
                } else {
                    out.push(b'4');
                    out.push(b'8')
                }
            }
            b'l' => out.push(b'5'),
            b'm' | b'n' => out.push(b'6'),
            b'r' => out.push(b'7'),
            b's' | b'z' => out.push(b'8'),
            _ => {}
        }
    }
    let mut res = String::with_capacity(out.len());
    for (i, &d) in out.iter().enumerate() {
        if (i == 0 || out[i - 1] != d) && (i == 0 || d != b'0') {
            res.push(d as char);
        }
    }
    res
}

/// A stable 32-bit hash of a phonetic code (FNV-1a).
pub fn code_hash(code: &str) -> u32 {
    code.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193))
}

const SUFFIX_DE: &[&str] = &[
    "strasse",
    "gasse",
    "platz",
    "weg",
    "allee",
    "ring",
    "gurtel",
    "kai",
    "ufer",
    "markt",
    "berg",
    "hof",
    "bahnhof",
    "brucke",
    "steig",
    "zeile",
    "promenade",
    "park",
    "siedlung",
    "kirche",
    "graben",
    "steg",
    "stiege",
    "kogel",
    "damm",
    "chaussee",
];
const SUFFIX_NL: &[&str] = &["straat", "laan", "weg", "plein", "gracht", "kade", "dijk", "singel", "steeg"];

const STREET_KIND_DE: &[&str] = &[
    "strasse",
    "gasse",
    "weg",
    "allee",
    "platz",
    "ring",
    "gurtel",
    "kai",
    "ufer",
    "steig",
    "zeile",
    "promenade",
    "damm",
    "chaussee",
    "pfad",
    "steg",
    "stiege",
];
const STREET_KIND_NL: &[&str] = &["straat", "laan", "weg", "plein", "gracht", "kade", "dijk", "singel", "steeg", "pad", "dreef"];
const STREET_KIND_EN: &[&str] = &[
    "st", "rd", "ave", "blvd", "dr", "ln", "ct", "sq", "pl", "way", "terrace", "crescent", "close", "parkway", "pkwy", "hwy",
];
const STREET_KIND_FR: &[&str] = &["rue", "av", "bd", "pl", "allee", "chemin", "impasse", "quai", "cours", "route", "passage", "faubourg"];
const STREET_KIND_ES: &[&str] = &["calle", "av", "plaza", "paseo", "pasaje", "camino", "carrera", "ronda"];
const STREET_KIND_IT: &[&str] = &["via", "viale", "pza", "corso", "largo", "vicolo", "strada"];
const STREET_KIND_PT: &[&str] = &["r", "av", "praca", "travessa", "estrada", "alameda"];
const STREET_KIND_PL: &[&str] = &[
    "ulica", "aleja", "aleje", "plac", "osiedle", "rynek", "bulwar", "skwer", "rondo", "droga", "szosa", "wybrzeze", "trakt", "pasaz",
];
const STREET_KIND_CS: &[&str] = &["ulice", "namesti", "trida", "nabrezi", "sidliste", "cesta", "alej", "sad", "sady", "pasaz"];
const STREET_KIND_SK: &[&str] = &["ulica", "namestie", "trieda", "nabrezie", "sidlisko", "cesta", "alej"];
const STREET_KIND_RU: &[&str] = &[
    "улица", "переулок", "проспект", "набережная", "бульвар", "площадь", "шоссе", "тупик", "проезд", "аллея", "тракт", "линия", "вал", "спуск",
];
const STREET_KIND_UK: &[&str] = &[
    "вулиця", "провулок", "проспект", "набережна", "бульвар", "площа", "шосе", "тупик", "проізд", "алея", "узвіз", "маидан",
];
const STREET_KIND_KK: &[&str] = &["көшесі", "даңғылы", "орамы", "алаңы", "тасжолы", "жолы", "тұиығы"];
const STREET_KIND_TR: &[&str] = &["caddesi", "cadde", "sokak", "sokagi", "bulvari", "bulvar", "meydani", "yolu"];
const STREET_KIND_BG: &[&str] = &["улица", "булевард", "площад"];
const STREET_KIND_YU: &[&str] = &["ulica", "bulevar", "trg", "cesta", "улица", "булевар"];
const STREET_KIND_RO: &[&str] = &["strada", "bulevardul", "soseaua", "calea", "aleea", "piata", "intrarea", "splaiul", "drumul", "pasajul"];
const STREET_KIND_HU: &[&str] = &["utca", "ut", "ter", "korut", "rakpart", "sugarut", "setany", "koz", "sor", "fasor", "dulo"];
const STREET_KIND_EL: &[&str] = &["οδοσ", "λεωφοροσ", "πλατεια", "παροδοσ", "παραλια", "ακτη", "leoforos", "odos"];
const STREET_KIND_SV: &[&str] = &["gatan", "vagen", "platsen", "torget", "grand", "allen", "stigen", "esplanaden"];
const STREET_KIND_NO: &[&str] = &["gata", "gate", "veien", "vei", "vegen", "plass", "torget", "alle"];
const STREET_KIND_DA: &[&str] = &["gade", "vej", "alle", "boulevard", "plads", "torv", "strade", "sti"];
const STREET_KIND_FI: &[&str] = &["katu", "tie", "polku", "kuja", "tori", "aukio", "raitti", "bulevardi", "ranta"];
const STREET_KIND_LT: &[&str] = &["gatve", "g", "prospektas", "pr", "aleja", "al", "plentas", "aikste", "skersgatvis", "takas", "kelias"];
const STREET_KIND_LV: &[&str] = &["iela", "bulvaris", "prospekts", "gatve", "laukums", "aleja", "dambis", "krastmala"];
const STREET_KIND_ET: &[&str] = &["tanav", "maantee", "puiestee", "tee", "plats", "valjak"];
const STREET_KIND_ID: &[&str] = &["jalan", "jl", "jln", "gang", "gg", "lorong", "persiaran", "lebuh", "lebuhraya", "taman"];
const STREET_KIND_VI: &[&str] = &["duong", "pho", "ngo", "hem", "ngach"];
const STREET_KIND_AR: &[&str] = &["شارع", "طريق", "ميدان", "جاده", "زقاق", "ساحه"];
const STREET_KIND_HE: &[&str] = &["רחוב", "שדרות", "דרך", "סמטה", "כיכר", "כביש"];
const STREET_KIND_UZ: &[&str] = &["kochasi", "kuchasi", "shohkochasi", "кўчаси"];
const STREET_KIND_AZ: &[&str] = &["kucesi", "prospekti", "dongesi", "meydani", "yolu"];
const STREET_KIND_IS: &[&str] = &["gata", "braut", "vegur", "stigur", "torg"];
const STREET_KIND_SQ: &[&str] = &["rruga", "bulevardi", "sheshi", "lagjja"];
const STREET_KIND_KA: &[&str] = &["ქუჩა", "გამზირი", "ჩიხი", "შესახვევი", "მოედანი"];
const STREET_KIND_HY: &[&str] = &["փողոց", "պողոտա", "նրբանցք", "հրապարակ"];
const STREET_KIND_FA: &[&str] = &["خيابان", "كوچه", "بلوار", "ميدان", "بزرگراه"];
const STREET_KIND_TH: &[&str] = &["ถนน", "ซอย"];
const STREET_KIND_KO: &[&str] = &["대로", "로", "길"];
const STREET_KIND_TL: &[&str] = &["barangay", "subdivision", "kalye"];

const STREET_KIND_TABLES: [&[&str]; 40] = [
    STREET_KIND_DE, STREET_KIND_EN, STREET_KIND_FR, STREET_KIND_NL, STREET_KIND_ES, STREET_KIND_PT, STREET_KIND_IT, STREET_KIND_PL,
    STREET_KIND_CS, STREET_KIND_SK, STREET_KIND_RU, STREET_KIND_UK, STREET_KIND_KK, STREET_KIND_TR, STREET_KIND_BG, STREET_KIND_YU,
    STREET_KIND_RO, STREET_KIND_HU, STREET_KIND_EL, STREET_KIND_SV, STREET_KIND_NO, STREET_KIND_DA, STREET_KIND_FI, STREET_KIND_LT,
    STREET_KIND_LV, STREET_KIND_ET, STREET_KIND_ID, STREET_KIND_VI, STREET_KIND_AR, STREET_KIND_HE, STREET_KIND_UZ, STREET_KIND_AZ,
    STREET_KIND_IS, STREET_KIND_SQ, STREET_KIND_KA, STREET_KIND_HY, STREET_KIND_FA, STREET_KIND_TH, STREET_KIND_KO, STREET_KIND_TL,
];

/// Whether `w` (in canonical index form) is a generic thoroughfare kind word for `langs` (e.g. `strasse`,
/// `gasse`, `weg`, `allee`, `platz`, `promenade` in German, `ulica` in Polish, `улица`/`переулок` in Russian,
/// `көшесі` in Kazakh, `jalan` in Indonesian/Malay, `شارع` in Arabic, `רחוב` in Hebrew).
pub fn is_street_kind(w: &str, mut langs: u64) -> bool {
    if langs == 0 || w.len() > 24 {
        return false;
    }
    while langs != 0 {
        let idx = langs.trailing_zeros() as usize;
        langs &= langs - 1;
        if let Some(&t) = STREET_KIND_TABLES.get(idx) {
            if t.contains(&w) {
                return true;
            }
        }
    }
    false
}

/// Maximum custom street-type synonym pairs stored in one shard's metadata.
pub const MAX_SYNONYMS: usize = 4096;

/// Looks up `w` in sorted custom `(abbr, canonical)` synonyms and returns either the canonical target or `w`.
/// Zero heap allocations and zero cost when `synonyms` is empty.
#[inline]
pub fn synonym_of<'a>(w: &'a str, synonyms: &'a [(String, String)]) -> &'a str {
    if synonyms.is_empty() {
        return w;
    }
    match synonyms.binary_search_by(|(from, _)| from.as_str().cmp(w)) {
        Ok(i) => synonyms[i].1.as_str(),
        Err(_) => w,
    }
}

/// Applies sorted custom `(abbr, canonical)` synonyms in place. Zero cost when `synonyms` is empty.
#[inline]
pub fn apply_synonyms(words: &mut [String], synonyms: &[(String, String)]) {
    if synonyms.is_empty() {
        return;
    }
    for w in words.iter_mut() {
        if let Ok(i) = synonyms.binary_search_by(|(from, _)| from.as_str().cmp(w.as_str())) {
            w.clone_from(&synonyms[i].1);
        }
    }
}

/// Loads custom street-type synonyms from a TSV file for `tachyon build --street-synonyms <file.tsv>`.
/// Each non-empty, non-`#` line has either:
/// - `abbr<TAB>canonical` (applies to every shard via key `"*"`)
/// - `cc<TAB>abbr<TAB>canonical` (applies only to country `cc`, or `"*"` for all shards)
pub fn load_synonyms(path: &std::path::Path) -> Result<std::collections::BTreeMap<String, Vec<(String, String)>>, String> {
    const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!("{}: file exceeds 4 MB limit", path.display()));
    }
    let raw = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut by_cc: std::collections::BTreeMap<String, Vec<(String, String)>> = std::collections::BTreeMap::new();
    for (lineno, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        let (cc, raw_from, raw_to) = match cols.as_slice() {
            [a, b] => ("*".to_string(), *a, *b),
            [c, a, b] => (c.to_ascii_lowercase(), *a, *b),
            _ => return Err(format!("{}:{}: expected 2 or 3 tab-separated columns", path.display(), lineno + 1)),
        };
        let from = fold(raw_from);
        let to = fold(raw_to);
        if from.is_empty() || to.is_empty() || from.contains(' ') || to.contains(' ') {
            return Err(format!("{}:{}: synonym keys and targets must be single words", path.display(), lineno + 1));
        }
        if from == to {
            continue;
        }
        let entry = by_cc.entry(cc).or_default();
        if entry.len() >= MAX_SYNONYMS {
            return Err(format!("{}: exceeds {MAX_SYNONYMS} synonyms for one country", path.display()));
        }
        entry.push((from, to));
    }
    for list in by_cc.values_mut() {
        list.sort_by(|a, b| a.0.cmp(&b.0));
        list.dedup_by(|a, b| a.0 == b.0);
    }
    Ok(by_cc)
}

/// Merges wildcard `"*"` and country-specific synonyms into one sorted, deduplicated list for `cc`.
pub fn synonyms_for_cc(map: &std::collections::BTreeMap<String, Vec<(String, String)>>, cc: &str) -> Vec<(String, String)> {
    let mut merged: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    if let Some(global) = map.get("*") {
        for (k, v) in global {
            merged.insert(k.clone(), v.clone());
        }
    }
    if let Some(local) = map.get(cc) {
        for (k, v) in local {
            merged.insert(k.clone(), v.clone());
        }
    }
    merged.into_iter().take(MAX_SYNONYMS).collect()
}

/// The last part of a compound street or place name: "mariahilferstrasse" is ("mariahilfer", "strasse").
pub fn split_suffix(w: &str, langs: u64) -> Option<(&str, &'static str)> {
    for (l, list) in [(DE, SUFFIX_DE), (NL, SUFFIX_NL)] {
        if langs & l == 0 {
            continue;
        }
        for s in list {
            if w.len() >= s.len() + 3 && w.ends_with(s) && w.is_char_boundary(w.len() - s.len()) {
                return Some((&w[..w.len() - s.len()], s));
            }
        }
    }
    None
}

/// The letters a word has, one bit each: a word missing more of the query's letters than the typos allowed
/// cannot be a match, and that takes one AND and one popcount to know.
pub fn mask(w: &str) -> u64 {
    let mut m = 0u64;
    for c in w.chars() {
        m |= match c {
            'a'..='z' => 1 << (c as u8 - b'a'),
            '0'..='9' => 1 << (26 + c as u8 - b'0'),
            c => 1 << (36 + (c as u32 % 28)),
        };
    }
    m
}

/// `mask` folded onto 32 bits (a v4 shard of layout revision 2 stores this). Each folded bit stands for one or two
/// letters, so a word passes the letter test folded whenever it passes it whole: the filter lets through as many
/// words or more, never fewer.
pub fn fold_mask(m: u64) -> u32 {
    (m | m >> 32) as u32
}

/// The pairs of neighbouring letters a word has, hashed onto 64 bits. One typo destroys at most three pairs, so
/// a word that lacks more of the query's pairs than that is no match; this sieve passes far fewer words than
/// the letters alone.
pub fn pairs(w: &str) -> u64 {
    let mut m = 0u64;
    let mut prev = None;
    for c in w.chars() {
        if let Some(p) = prev {
            let h = (p as u32).wrapping_mul(0x9E37_79B1) ^ (c as u32).wrapping_mul(0x85EB_CA6B);
            m |= 1 << ((h.wrapping_mul(0xC2B2_AE35) >> 26) & 63);
        }
        prev = Some(c);
    }
    m
}

/// Optimal string alignment distance (a swapped pair of letters is one typo), or None beyond `max`.
/// Works on the stack; words longer than 63 units are never close.
pub fn osa<T: Copy + PartialEq>(a: &[T], b: &[T], max: usize) -> Option<usize> {
    let (n, m) = (a.len(), b.len());
    if n.abs_diff(m) > max {
        return None;
    }
    if n == 0 || m == 0 {
        return (n.max(m) <= max).then_some(n.max(m));
    }
    const W: usize = 64;
    if m + 1 > W {
        return None;
    }
    let mut pp = [0usize; W];
    let mut p = [0usize; W];
    for (j, x) in p.iter_mut().enumerate().take(m + 1) {
        *x = j;
    }
    let mut c = [0usize; W];
    for i in 1..=n {
        c[0] = i;
        let mut row_min = c[0];
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (p[j] + 1).min(c[j - 1] + 1).min(p[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(pp[j - 2] + 1);
            }
            c[j] = v;
            row_min = row_min.min(v);
        }
        if row_min > max {
            return None;
        }
        std::mem::swap(&mut pp, &mut p);
        std::mem::swap(&mut p, &mut c);
    }
    (p[m] <= max).then_some(p[m])
}

/// `osa` on two words: bytes when both are ASCII, characters otherwise.
pub fn word_distance(a: &str, b: &str, max: usize) -> Option<usize> {
    if a.is_ascii() && b.is_ascii() {
        return osa(a.as_bytes(), b.as_bytes(), max);
    }
    let mut x = [' '; 64];
    let mut y = [' '; 64];
    let (mut n, mut m) = (0, 0);
    for c in a.chars().take(64) {
        x[n] = c;
        n += 1;
    }
    for c in b.chars().take(64) {
        y[m] = c;
        m += 1;
    }
    osa(&x[..n], &y[..m], max)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_uk_postcodes() {
        let p = parse("227 West George Street, G2 2ND Glasgow");
        assert_eq!(p.nums, vec![("227".to_string(), 3), ("g22nd".to_string(), 0)]);
        assert_eq!(words(&p.text, EN), vec!["west", "george", "st", "glasgow"]);
        let p = parse("10 Downing Street, London SW1A 2AA");
        assert_eq!(p.nums, vec![("10".to_string(), 2), ("sw1a2aa".to_string(), 0)]);
        let p = parse("3 Oxford Street, CA14 2AL Workington");
        assert_eq!(p.nums, vec![("3".to_string(), 1), ("ca142al".to_string(), 0)]);
        let p = parse("Kenmure Drive, G642RQ Glasgow");
        assert_eq!(p.nums, vec![("g642rq".to_string(), 0)]);
        // an outward code alone, or a word of that shape, stays text
        let p = parse("A1 Road, Newark");
        assert!(p.nums.is_empty());
    }

    #[test]
    fn parses_nl_postcodes_and_street_kinds() {
        let p = parse_for("Croeselaan 18 3521 CB Utrecht Nederland", PostcodeMode::Nl);
        assert_eq!(p.nums, vec![("18".to_string(), 2), ("3521cb".to_string(), 0)]);
        assert_eq!(words(&p.text, NL), vec!["croeselaan", "utrecht", "nederland"]);
        let p = parse_for("Croeselaan 18 3521cb Utrecht", PostcodeMode::Nl);
        assert_eq!(p.nums, vec![("18".to_string(), 2), ("3521cb".to_string(), 0)]);
        // PostNL excludes SA, SD, SS; punctuated abbreviations ("St.") stay text
        let p = parse_for("3521 SS Utrecht", PostcodeMode::Nl);
        assert_eq!(p.nums, vec![("3521".to_string(), 4)]);
        let p = parse_for("3521 St. Utrecht", PostcodeMode::Nl);
        assert_eq!(p.nums, vec![("3521".to_string(), 4)]);
        // Non-NL shards never merge 4-digit + 2-letter tokens ("3100 St Pölten", "1010 Am Graben", "1234 NE Main St")
        let p = parse("3100 St Pölten");
        assert_eq!(p.nums, vec![("3100".to_string(), 4)]);
        assert_eq!(words(&p.text, DE), vec!["sankt", "polten"]);
        let p = parse("1010 Am Graben");
        assert_eq!(p.nums, vec![("1010".to_string(), 4)]);
        assert_eq!(words(&p.text, DE), vec!["am", "graben"]);
        let p = parse("1234 NE Main St");
        assert_eq!(p.nums, vec![("1234".to_string(), 4)]);
        assert_eq!(words(&p.text, EN), vec!["ne", "main", "st"]);
        // Generic street kinds are language-gated
        assert!(is_street_kind("strasse", DE));
        assert!(is_street_kind("gasse", DE));
        assert!(is_street_kind("weg", DE));
        assert!(is_street_kind("allee", DE));
        assert!(!is_street_kind("kohler", DE));
        assert!(!is_street_kind("gasse", EN));
        assert!(is_street_kind("laan", NL));
    }

    #[test]
    fn parses_numbers() {
        let p = parse("Mariahilfer Straße 120, Wien");
        assert_eq!(p.nums, vec![("120".to_string(), 3)]);
        assert_eq!(words(&p.text, DE), vec!["mariahilfer", "strasse", "wien"]);
        let p = parse("国道266号, 熊本市");
        assert!(p.nums.is_empty());
        assert_eq!(words(&p.text, 0), vec!["国道", "266", "号", "熊本", "本市"]);
        let p = parse("丸の内１−９−１");
        assert_eq!(p.nums, vec![("191".to_string(), 1)]);
        assert_eq!(words(&p.text, 0), vec!["丸の", "の内"]);
        let p = parse("佐久市岩村田604番3号");
        assert_eq!(p.nums, vec![("6043".to_string(), 3)]);
        let p = parse("上小口一丁目3-54");
        assert_eq!(p.nums, vec![("354".to_string(), 1)]);
        assert_eq!(words(&p.text, 0), vec!["上小", "小口", "1", "丁目"]);
        let p = parse("US-101");
        assert_eq!(words(&p.text, EN), vec!["us", "101"]);
        assert_eq!(normalize_numbers("二十三番地"), "23");
        let p = parse("Sakuragaoka 3-chome");
        assert_eq!(words(&p.text, 0), vec!["sakuragaoka", "chome"]);
        assert_eq!(normalize_numbers("A23"), "A23");
        // spaced house-number letter suffixes ("12 a" -> "12a"), without merging across commas, abbreviations or postcodes
        let p = parse("Mariahilfer Straße 12 a, Wien");
        assert_eq!(p.nums, vec![("12a".to_string(), 2)]);
        assert_eq!(words(&p.text, DE), vec!["mariahilfer", "strasse", "wien"]);
        let p = parse("12 A Hauptstraße");
        assert_eq!(p.nums, vec![("12a".to_string(), 2)]);
        assert_eq!(words(&p.text, DE), vec!["hauptstrasse"]);
        let p = parse("Hauptstraße 12-14 b");
        assert_eq!(p.nums, vec![("1214b".to_string(), 2)]);
        let p = parse("Hauptstraße 12, a");
        assert_eq!(p.nums, vec![("12".to_string(), 2)]);
        assert_eq!(words(&p.text, DE), vec!["hauptstrasse", "a"]);
        let p = parse("1010 a");
        assert_eq!(p.nums, vec![("1010".to_string(), 4)]);
        assert_eq!(words(&p.text, DE), vec!["a"]);
        let p = parse("Hauptstraße 12 a. M.");
        assert_eq!(p.nums, vec![("12".to_string(), 2)]);
        assert_eq!(words(&p.text, DE), vec!["hauptstrasse", "a", "m"]);
        // cardinal directional prefixes after house numbers stay text ("350 N State St"), while trailing
        // house-number letters ("Hauptstraße 12 e", "12 e, Wien", "Hauptstraße 12 e Wien") still attach
        let p = parse("350 N State St Salt Lake City");
        assert_eq!(p.nums, vec![("350".to_string(), 3)]);
        assert_eq!(words(&p.text, EN), vec!["n", "state", "st", "salt", "lake", "city"]);
        let p = parse("Salt Lake City, 350 N State St");
        assert_eq!(p.nums, vec![("350".to_string(), 3)]);
        assert_eq!(words(&p.text, EN), vec!["salt", "lake", "city", "n", "state", "st"]);
        let p = parse("Salt Lake City 350 N State St");
        assert_eq!(p.nums, vec![("350".to_string(), 3)]);
        assert_eq!(words(&p.text, EN), vec!["salt", "lake", "city", "n", "state", "st"]);
        let p = parse("Hauptstraße 12 e");
        assert_eq!(p.nums, vec![("12e".to_string(), 2)]);
        let p = parse("Hauptstraße 12 e, Wien");
        assert_eq!(p.nums, vec![("12e".to_string(), 2)]);
        let p = parse("Hauptstraße 12 e Wien");
        assert_eq!(p.nums, vec![("12e".to_string(), 2)]);
        let p = parse("12 e, Wien");
        assert_eq!(p.nums, vec![("12e".to_string(), 2)]);
        assert_eq!(p.comma_at, Some(0));
        // comma_at records the exact byte split after the first comma
        let p = parse("Am Graben 5, Wesel am Rhein");
        let at = p.comma_at.unwrap();
        assert_eq!(words(&p.text[..at], DE), vec!["am", "graben"]);
        assert_eq!(words(&p.text[at..], DE), vec!["wesel", "am", "rhein"]);
        let p = parse("Berlin, 10115");
        let at = p.comma_at.unwrap();
        assert_eq!(words(&p.text[..at], DE), vec!["berlin"]);
        assert!(words(&p.text[at..], DE).is_empty());
        assert_eq!(parse("Stephansplatz Wien").comma_at, None);
        // house-number prefixes (N°/Nº/Nr./No.), unit/apartment designators after a house number,
        // and missing space after abbreviation dot before house number
        let p = parse("PJE. LAS ACACIAS N°681 DEPTO 503, Santiago");
        assert_eq!(p.nums, vec![("681".to_string(), 3)]);
        assert_eq!(words(&p.text, ES), vec!["pasaje", "las", "acacias", "santiago"]);
        let p = parse("Gral. Baquedano Nº 42 Piso 3");
        assert_eq!(p.nums, vec![("42".to_string(), 2)]);
        assert_eq!(words(&p.text, ES), vec!["general", "baquedano"]);
        let p = parse("Pdte. Riesco 5561 Of 204");
        assert_eq!(p.nums, vec![("5561".to_string(), 4)]);
        assert_eq!(words(&p.text, ES), vec!["presidente", "riesco"]);
        let p = parse("Mariahilfer Straße 120 Top 5, 1070 Wien");
        assert_eq!(p.nums, vec![("120".to_string(), 3), ("1070".to_string(), 4)]);
        assert_eq!(words(&p.text, DE), vec!["mariahilfer", "strasse", "wien"]);
        let p = parse("Hauptstraße Nr. 12 Tür 4");
        assert_eq!(p.nums, vec![("12".to_string(), 2)]);
        assert_eq!(words(&p.text, DE), vec!["hauptstrasse"]);
        // unit word before any house number stays street name
        let p = parse("Top Street 5");
        assert_eq!(p.nums, vec![("5".to_string(), 1)]);
        assert_eq!(words(&p.text, EN), vec!["top", "st"]);
        // missing space after abbreviation dot before house number
        let p = parse("Giesbergstr.27, 34117 Kassel");
        assert_eq!(p.nums, vec![("27".to_string(), 2), ("34117".to_string(), 5)]);
        assert_eq!(words(&p.text, DE), vec!["giesbergstrasse", "kassel"]);
    }
    #[test]
    fn folds() {
        assert_eq!(fold("Mariahilfer Straße 12"), "mariahilfer strasse 12");
        assert_eq!(fold("  Café  Central!"), "cafe central");
        assert_eq!(fold("Maria-Theresien-Straße"), "maria theresien strasse");
        assert_eq!(fold("Łódź"), "lodz");
        assert_eq!(fold("Ærøskøbing"), "aeroskobing");
        assert_eq!(fold("Москва́"), "москва");
        assert_eq!(fold("Αθήνα"), "αθηνα");
        assert_eq!(fold("الْقَاهِرَة"), "القاهره");
        assert_eq!(fold("서울특별시"), "서울특별시");
        assert_eq!(fold("दिल्ली"), "दिल्ली");
        // ASCII fast path handles punctuation, leading/trailing spaces, digits and case identically
        assert_eq!(fold("  --Stephans-Platz 12/A!!  "), "stephans platz 12 a");
        assert_eq!(fold("   "), "");
        assert_eq!(fold("ABC123"), "abc123");
    }
    #[test]
    fn german_rules() {
        assert_eq!(words("Mariahilfer Str. 12", DE), vec!["mariahilfer", "strasse", "12"]);
        assert_eq!(words("Schoenbrunn", DE), words("Schönbrunn", DE));
        assert_eq!(words("St. Pölten", DE), vec!["sankt", "polten"]);
        assert_eq!(words("Hauptstr", DE), vec!["hauptstrasse"]);
        assert_eq!(split_suffix("mariahilferstrasse", DE), Some(("mariahilfer", "strasse")));
        assert_eq!(split_suffix("mariahilferstrasse", EN), None);
    }
    #[test]
    fn english_rules() {
        assert_eq!(words("Baker Street", EN), vec!["baker", "st"]);
        assert_eq!(words("St. James's Square", EN), vec!["st", "james", "s", "sq"]);
        assert_eq!(prefix_alts("stree", EN), vec!["st"]);
        assert!(prefix_alts("northw", EN).contains(&"nw"));
        assert_eq!(directional_alt("n", EN), Some("north"));
        assert_eq!(directional_alt("north", EN), Some("n"));
        assert_eq!(directional_alt("nw", EN), Some("northwest"));
        assert_eq!(directional_alt("northwest", EN), Some("nw"));
        assert_eq!(directional_alt("n", DE), None);
        assert_eq!(words("Rue Saint-Honoré", 0), vec!["rue", "saint", "honore"]);
        assert_eq!(strip_country_qualifier("Cambridge, UK"), Some(("Cambridge", "gb")));
        assert_eq!(strip_country_qualifier("Cambridge, U.K."), Some(("Cambridge", "gb")));
        assert_eq!(strip_country_qualifier("10 Downing St, London, UK"), Some(("10 Downing St, London", "gb")));
        assert_eq!(strip_country_qualifier("Austin, USA"), Some(("Austin", "us")));
        assert_eq!(strip_country_qualifier("Austin, U.S.A."), Some(("Austin", "us")));
        assert_eq!(strip_country_qualifier("Dubai, UAE"), Some(("Dubai", "ae")));
        assert_eq!(strip_country_qualifier("HSBC UK"), None);
        assert_eq!(strip_country_qualifier("UK"), None);
        assert_eq!(strip_country_qualifier(", UK"), None);
        assert_eq!(strip_country_qualifier("Berlin, DE"), None);
    }
    #[test]
    fn scripts_without_spaces() {
        assert_eq!(words("東京タワー", 0), vec!["東京", "京た", "たわ"]);
        assert_eq!(words("とうきょう　１２３", 0), words("トウキョウ 123", 0));
        assert_eq!(words("ｲﾍﾞﾝﾄﾊﾞｰ", 0), words("イベントバー", 0));
        assert_eq!(words("東北たﾞへﾞさ", 0), words("東北だべさ", 0));
        assert_eq!(fold("がっこう"), fold("かっこう"));
        assert_eq!(words("東", 0), vec!["東"]);
        assert_eq!(words("Tokyo 東京", 0), vec!["tokyo", "東京"]);
        assert_eq!(words("ถนนสุขุมวิท", 0).len(), 10);
        assert!(is_ngram_script('東'));
        assert!(is_ngram_script('ｱ'));
        assert!(!is_ngram_script('ö'));
        assert!(!is_ngram_script('а'));
    }
    #[test]
    fn transliterates() {
        assert_eq!(translit("москва").as_deref(), Some("moskva"));
        assert_eq!(translit("αθηνα").as_deref(), Some("athina"));
        assert_eq!(translit("ερμου").as_deref(), Some("ermou"));
        assert_eq!(translit("wien"), None);
    }
    #[test]
    fn koeln_codes() {
        assert_eq!(koeln("thalia"), koeln("dalia"));
        assert_eq!(koeln("weyringer"), koeln("weiringer"));
        assert_eq!(koeln("mullerludenscheidt"), "65752682");
    }
    #[test]
    fn distances() {
        assert_eq!(osa(b"salzbrug", b"salzburg", 1), Some(1));
        assert_eq!(osa(b"innsbruk", b"innsbruck", 1), Some(1));
        assert_eq!(osa(b"stefansplatz", b"stephansplatz", 2), Some(2));
        assert_eq!(osa(b"abc", b"xyz", 1), None);
        assert_eq!(word_distance("москва", "мосвка", 1), Some(1));
    }
    #[test]
    fn parses_international_postcodes() {
        // Canada (unconditional)
        let p = parse("24 Sussex Dr, Ottawa K1A 0A2");
        assert_eq!(p.nums, vec![("24".to_string(), 2), ("k1a0a2".to_string(), 0)]);
        assert_eq!(p.text, "Sussex Dr Ottawa");
        let p = parse("K1A0B1");
        assert_eq!(p.nums, vec![("k1a0b1".to_string(), 0)]);
        // Ireland Eircode (gated to IE)
        let p = parse_for("15 Grafton Street, D02 X285", PostcodeMode::Ie);
        assert_eq!(p.nums, vec![("15".to_string(), 2), ("d02x285".to_string(), 0)]);
        assert_eq!(p.text, "Grafton Street");
        let p = parse_for("D6W H522 Dublin", PostcodeMode::Ie);
        assert_eq!(p.nums, vec![("d6wh522".to_string(), 0)]);
        // Does not swallow ordinary 4-letter English word after routing-key-like token
        let p = parse_for("D02 Park Dublin", PostcodeMode::Ie);
        assert!(p.nums.is_empty());
        // Brazil & Portugal hyphenated postcodes (unconditional)
        let p = parse("Av. Paulista 1000, 01310-100 São Paulo");
        assert_eq!(p.nums, vec![("1000".to_string(), 4), ("01310100".to_string(), 0)]);
        let p = parse("Rua Augusta 10, 1100-053 Lisboa");
        assert_eq!(p.nums, vec![("10".to_string(), 2), ("1100053".to_string(), 0)]);
        // Poland NN-NNN (gated to PL)
        let p = parse_for("ul. Floriańska 1, 31-019 Kraków", PostcodeMode::Pl);
        assert_eq!(p.nums, vec![("1".to_string(), 1), ("31019".to_string(), 0)]);
        // CZ/SK/SE spaced NNN NN (gated to Spaced5)
        let p = parse_for("Václavské náměstí 12, 110 00 Praha", PostcodeMode::Spaced5);
        assert_eq!(p.nums, vec![("12".to_string(), 2), ("11000".to_string(), 0)]);
        let p = parse_for("Sveavägen 50, 111 22 Stockholm", PostcodeMode::Spaced5);
        assert_eq!(p.nums, vec![("50".to_string(), 2), ("11122".to_string(), 0)]);
    }
    #[test]
    fn extended_global_languages() {
        assert_eq!(words("Borgartun gt.", IS), vec!["borgartun", "gata"]);
        assert_eq!(words("Rr. Myslym Shyri", SQ), vec!["rruga", "myslym", "shyri"]);
        assert_eq!(words("Blv. Dëshmorët", SQ), vec!["bulevardi", "deshmoret"]);
        assert_eq!(words("ქ. რუსთაველის გამზ.", KA), vec!["ქუჩა", "რუსთაველის", "გამზირი"]);
        assert_eq!(words("Աբովյան փ.", HY), vec!["աբովյան", "փողոց"]);
        assert_eq!(words("خ. ولیعصر", FA), vec!["خيابان", "وليعصر"]);
        assert_eq!(words("ถ. สุขุมวิท", TH)[..2], ["ถน", "นน"]);
        assert_eq!(words("ซ. ทองหล่อ", TH)[..2], ["ซอ", "อย"]);
        assert_eq!(words("Brgy. San Antonio", TL), vec!["barangay", "san", "antonio"]);
        assert_eq!(words("Diag. 74 Transv. 12 Mz. 5", ES), vec!["diagonal", "74", "transversal", "12", "manzana", "5"]);
        assert_eq!(country_langs("ph"), EN | TL);
        assert_eq!(country_langs("ir"), FA);
        assert_eq!(country_langs("is"), IS);
        assert_eq!(country_langs("al"), SQ);
        assert_eq!(country_langs("ge"), KA);
        assert_eq!(country_langs("am"), HY);
        assert_eq!(country_langs("th"), TH);
        assert_eq!(country_langs("kr"), KO);
    }
}

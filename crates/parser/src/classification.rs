//! Port of `classification/`: one variant per JS classification class.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    Alpha,
    AlphaNumeric,
    Area,
    Chain,
    Country,
    Directional,
    EndToken,
    EndTokenSingleCharacter,
    GivenName,
    HouseNumber,
    Intersection,
    Locality,
    MiddleInitial,
    MultiStreet,
    Numeric,
    Ordinal,
    Person,
    PersonalSuffix,
    PersonalTitle,
    Place,
    Postcode,
    Punctuation,
    Region,
    RoadType,
    SingleAlpha,
    StartToken,
    StopWord,
    Street,
    StreetName,
    StreetPrefix,
    StreetProperName,
    StreetSuffix,
    Subdivision,
    Surname,
    Toponym,
    Unit,
    UnitType,
    Venue,
}

impl Class {
    /// The JS class name (`constructor.name`).
    pub fn name(self) -> &'static str {
        use Class::*;
        match self {
            Alpha => "AlphaClassification",
            AlphaNumeric => "AlphaNumericClassification",
            Area => "AreaClassification",
            Chain => "ChainClassification",
            Country => "CountryClassification",
            Directional => "DirectionalClassification",
            EndToken => "EndTokenClassification",
            EndTokenSingleCharacter => "EndTokenSingleCharacterClassification",
            GivenName => "GivenNameClassification",
            HouseNumber => "HouseNumberClassification",
            Intersection => "IntersectionClassification",
            Locality => "LocalityClassification",
            MiddleInitial => "MiddleInitialClassification",
            MultiStreet => "MultiStreetClassification",
            Numeric => "NumericClassification",
            Ordinal => "OrdinalClassification",
            Person => "PersonClassification",
            PersonalSuffix => "PersonalSuffixClassification",
            PersonalTitle => "PersonalTitleClassification",
            Place => "PlaceClassification",
            Postcode => "PostcodeClassification",
            Punctuation => "PunctuationClassification",
            Region => "RegionClassification",
            RoadType => "RoadTypeClassification",
            SingleAlpha => "SingleAlphaClassification",
            StartToken => "StartTokenClassification",
            StopWord => "StopWordClassification",
            Street => "StreetClassification",
            StreetName => "StreetNameClassification",
            StreetPrefix => "StreetPrefixClassification",
            StreetProperName => "StreetProperNameClassification",
            StreetSuffix => "StreetSuffixClassification",
            Subdivision => "SubdivisionClassification",
            Surname => "SurnameClassification",
            Toponym => "ToponymClassification",
            Unit => "UnitClassification",
            UnitType => "UnitTypeClassification",
            Venue => "VenueClassification",
        }
    }

    pub fn label(self) -> &'static str {
        use Class::*;
        match self {
            Alpha => "alpha",
            AlphaNumeric => "alphanumeric",
            Area => "area",
            Chain => "chain",
            Country => "country",
            Directional => "directional",
            EndToken => "end_token",
            EndTokenSingleCharacter => "end_token_single_character",
            GivenName => "given_name",
            HouseNumber => "housenumber",
            Intersection => "intersection",
            Locality => "locality",
            MiddleInitial => "middle_initial",
            MultiStreet => "multistreet",
            Numeric => "numeric",
            Ordinal => "ordinal",
            Person => "person",
            PersonalSuffix => "personal_suffix",
            PersonalTitle => "personal_title",
            Place => "place",
            Postcode => "postcode",
            Punctuation => "punctuation",
            Region => "region",
            RoadType => "road_type",
            SingleAlpha => "single_alpha",
            StartToken => "start_token",
            StopWord => "stop_word",
            Street => "street",
            StreetName => "street_name",
            StreetPrefix => "street_prefix",
            StreetProperName => "street_proper_name",
            StreetSuffix => "street_suffix",
            Subdivision => "subdivision",
            Surname => "surname",
            Toponym => "toponym",
            Unit => "unit",
            UnitType => "unit_type",
            Venue => "venue",
        }
    }

    /// Only public classifications appear in solutions.
    pub fn public(self) -> bool {
        use Class::*;
        matches!(self, Country | HouseNumber | Locality | Postcode | Region | Street | Unit | UnitType | Venue)
    }
}

#[derive(Debug, Clone)]
pub struct Classification {
    pub class: Class,
    pub confidence: f64,
    /// The keys of `meta.langs`, in insertion order. `None` if `meta.langs` is absent.
    pub langs: Option<Vec<String>>,
}

impl Classification {
    pub fn new(class: Class, confidence: f64) -> Self {
        // the JS `CountryClassification` ignores the confidence it gets
        let confidence = if class == Class::Country { 0.9 } else { confidence };
        Classification { class, confidence, langs: None }
    }
}

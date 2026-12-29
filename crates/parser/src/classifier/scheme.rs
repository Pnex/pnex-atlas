//! Port of `classifier/scheme/`: the schemes of the `CompositeClassifier`s.

use crate::classification::Class::{self, *};

pub struct Element {
    pub is: &'static [Class],
    pub not: &'static [Class],
    /// The optional classification of the matched phrase.
    pub class: Option<(Class, f64)>,
}

pub struct Scheme {
    pub confidence: f64,
    pub class: Class,
    pub scheme: &'static [Element],
}

pub static PERSON: &[Scheme] = &[
    // Anne Marie
    Scheme {
        confidence: 0.25,
        class: GivenName,
        scheme: &[
            Element { is: &[GivenName], not: &[Street, Intersection], class: None },
            Element { is: &[GivenName], not: &[Street, StreetPrefix, StopWord], class: None },
        ],
    },
    // Georges Bizet
    Scheme {
        confidence: 0.5,
        class: Person,
        scheme: &[
            Element { is: &[GivenName], not: &[Street, Intersection], class: None },
            Element { is: &[Surname], not: &[Street, StreetPrefix, StopWord], class: None },
        ],
    },
    // Rose de Lima
    Scheme {
        confidence: 0.5,
        class: Person,
        scheme: &[
            Element { is: &[GivenName], not: &[Street, Intersection], class: None },
            Element { is: &[StopWord], not: &[Street, Intersection], class: None },
            Element { is: &[Surname], not: &[Street, StreetPrefix, StopWord], class: None },
        ],
    },
    // Raul Leite Magalhães (first name, middle name, family name)
    // Donald W. Reynolds
    Scheme {
        confidence: 0.5,
        class: Person,
        scheme: &[
            Element { is: &[GivenName], not: &[Street, Intersection], class: None },
            Element { is: &[GivenName, Surname, MiddleInitial], not: &[Street, Intersection], class: None },
            Element { is: &[Surname], not: &[Street, StreetPrefix, StopWord], class: None },
        ],
    },
    // Unknown surname
    Scheme {
        confidence: 0.1,
        class: Person,
        scheme: &[
            Element { is: &[GivenName], not: &[Street, Intersection], class: None },
            Element { is: &[Alpha], not: &[Street, StreetPrefix, StopWord], class: None },
        ],
    },
    // Unknown surname
    Scheme {
        confidence: 0.1,
        class: Person,
        scheme: &[
            Element { is: &[GivenName], not: &[Street, Intersection], class: None },
            Element { is: &[StopWord], not: &[Street, Intersection], class: None },
            Element { is: &[Alpha], not: &[Street, StreetPrefix, StopWord], class: None },
        ],
    },
];

pub static STREET_NAME: &[Scheme] = &[
    // dos Fiéis, a Santa
    Scheme {
        confidence: 0.5,
        class: StreetName,
        scheme: &[
            Element { is: &[StopWord, SingleAlpha], not: &[Directional, Intersection], class: None },
            Element { is: &[Alpha, Person], not: &[Street, Intersection, StreetSuffix], class: None },
        ],
    },
    // Academia das Ciências, Sol a Santa
    Scheme {
        confidence: 0.5,
        class: StreetName,
        scheme: &[
            Element { is: &[Alpha], not: &[Street, Intersection, StopWord, SingleAlpha, StreetPrefix], class: None },
            Element { is: &[StopWord, SingleAlpha], not: &[Directional], class: None },
            Element { is: &[Alpha, Person], not: &[Street, Intersection, StreetSuffix], class: None },
        ],
    },
    // du 4 septembre
    Scheme {
        confidence: 0.5,
        class: StreetName,
        scheme: &[
            Element { is: &[StopWord], not: &[Intersection], class: None },
            Element { is: &[Numeric], not: &[Postcode], class: None },
            Element { is: &[Alpha], not: &[Street, Intersection, Locality], class: None },
        ],
    },
    // dos Fiéis de Deus
    Scheme {
        confidence: 0.5,
        class: StreetName,
        scheme: &[
            Element { is: &[StreetName], not: &[Street, Intersection], class: None },
            Element { is: &[StreetName], not: &[Street, Intersection], class: None },
        ],
    },
];

pub static STREET: &[Scheme] = &[
    // Main Street
    Scheme {
        confidence: 0.82,
        class: Street,
        scheme: &[
            Element { is: &[Alpha], not: &[Street, Intersection], class: None },
            Element { is: &[StreetSuffix], not: &[Street, Intersection], class: None },
        ],
    },
    // Rue Montmartre or Boulevard Charles De Gaulle
    Scheme {
        confidence: 0.88,
        class: Street,
        scheme: &[
            Element { is: &[StreetPrefix], not: &[Street, Intersection], class: None },
            Element { is: &[Alpha, Person, StreetName], not: &[Street, Intersection], class: None },
        ],
    },
    // 26th Street
    Scheme {
        confidence: 0.87,
        class: Street,
        scheme: &[
            Element { is: &[Ordinal], not: &[Street, Intersection], class: None },
            Element { is: &[StreetSuffix], not: &[Street, Intersection], class: None },
        ],
    },
    // 26 Street
    Scheme {
        confidence: 0.86,
        class: Street,
        scheme: &[
            Element { is: &[Numeric], not: &[Street, Intersection], class: None },
            Element { is: &[StreetSuffix], not: &[Street, Intersection, RoadType], class: None },
        ],
    },
    // The Stables
    Scheme {
        confidence: 0.82,
        class: Street,
        scheme: &[Element { is: &[StopWord], not: &[Street, Intersection], class: None }, Element { is: &[Place], not: &[Street, Intersection], class: None }],
    },
    // SW 26th
    Scheme {
        confidence: 0.77,
        class: Street,
        scheme: &[
            Element { is: &[Directional], not: &[Street, Intersection], class: None },
            Element { is: &[Ordinal], not: &[Street, Intersection], class: None },
        ],
    },
    // St Kilda Road
    Scheme {
        confidence: 0.85,
        class: Street,
        scheme: &[
            Element { is: &[PersonalSuffix], not: &[Street, Intersection], class: None },
            Element { is: &[StreetSuffix], not: &[Street, Intersection], class: None },
        ],
    },
    // N Main
    Scheme {
        confidence: 0.98,
        class: Street,
        scheme: &[
            Element { is: &[Directional], not: &[Intersection, Street], class: None },
            Element { is: &[Street], not: &[Intersection, Directional], class: None },
        ],
    },
    // Martin Luther King Blvd.
    Scheme {
        confidence: 0.82,
        class: Street,
        scheme: &[
            Element { is: &[Person], not: &[Street, Intersection], class: None },
            Element { is: &[StreetSuffix], not: &[Street, Intersection], class: None },
        ],
    },
    // Martin Luther King Jr. Blvd.
    Scheme {
        confidence: 0.81,
        class: Street,
        scheme: &[
            Element { is: &[Person], not: &[Street, Intersection], class: None },
            Element { is: &[PersonalSuffix], not: &[Street, Intersection], class: None },
            Element { is: &[StreetSuffix], not: &[Street, Intersection], class: None },
        ],
    },
    // Rue De Paris
    Scheme {
        confidence: 0.8,
        class: Street,
        scheme: &[
            Element { is: &[StreetPrefix], not: &[Street, Intersection], class: None },
            Element { is: &[StopWord], not: &[Street, Intersection], class: None },
            Element { is: &[Alpha, Person], not: &[Street, StreetPrefix], class: None },
        ],
    },
    // Boulevard De La Paix
    Scheme {
        confidence: 0.79,
        class: Street,
        scheme: &[
            Element { is: &[StreetPrefix], not: &[Street, Intersection], class: None },
            Element { is: &[StopWord], not: &[Street, Intersection], class: None },
            Element { is: &[StopWord], not: &[Street, Intersection], class: None },
            Element { is: &[Alpha], not: &[Street, StreetPrefix], class: None },
        ],
    },
    // Rue Saint Anne
    Scheme {
        confidence: 0.91,
        class: Street,
        scheme: &[
            Element { is: &[StreetPrefix], not: &[Street, Intersection], class: None },
            Element { is: &[PersonalTitle], not: &[Street, Intersection], class: None },
            Element { is: &[Alpha, GivenName, Person], not: &[Street, StreetPrefix], class: None },
        ],
    },
    // Aleja Wojska Polskiego
    Scheme {
        confidence: 0.91,
        class: Street,
        scheme: &[
            Element { is: &[StreetPrefix], not: &[Street, Intersection], class: None },
            Element { is: &[Place], not: &[Street, Intersection], class: None },
            Element { is: &[Alpha, GivenName, Person], not: &[Street, StreetPrefix], class: None },
        ],
    },
    // Aleja 11 Listopada
    Scheme {
        confidence: 0.84,
        class: Street,
        scheme: &[
            Element { is: &[StreetPrefix], not: &[Street, Intersection], class: None },
            Element { is: &[Numeric], not: &[Street, Intersection], class: None },
            Element { is: &[Alpha, GivenName, Person], not: &[Street, StreetPrefix], class: None },
        ],
    },
    // Boulevard du Général Charles De Gaulle
    Scheme {
        confidence: 0.81,
        class: Street,
        scheme: &[
            Element { is: &[StreetPrefix], not: &[Street, Intersection], class: None },
            Element { is: &[StopWord], not: &[Street, Intersection], class: None },
            Element { is: &[PersonalTitle], not: &[Street, Intersection], class: None },
            Element { is: &[Alpha, GivenName, Person], not: &[Street, StreetPrefix], class: None },
        ],
    },
    // Avenue Aristide Briand or Allée Victor Hugo
    Scheme {
        confidence: 0.92,
        class: Street,
        scheme: &[
            Element { is: &[StreetPrefix], not: &[Street, Intersection], class: None },
            Element { is: &[GivenName, Alpha], not: &[Street, Intersection], class: None },
            Element { is: &[Surname], not: &[Street, StreetPrefix], class: None },
        ],
    },
    // Broadway Market
    Scheme {
        confidence: 0.80,
        class: Street,
        scheme: &[
            Element { is: &[StreetProperName], not: &[Street, Intersection], class: None },
            Element { is: &[StreetSuffix], not: &[Street, Intersection], class: None },
        ],
    },
    // Broadway
    Scheme { confidence: 0.82, class: Street, scheme: &[Element { is: &[StreetProperName], not: &[Street, Intersection], class: None }] },
    // +++ Main Street
    Scheme {
        confidence: 0.84,
        class: Street,
        scheme: &[Element { is: &[Alpha], not: &[Street, Intersection, StopWord], class: None }, Element { is: &[Street], not: &[Directional], class: None }],
    },
    // Highway 27
    Scheme {
        confidence: 0.84,
        class: Street,
        scheme: &[Element { is: &[RoadType, Toponym], not: &[], class: None }, Element { is: &[Numeric], not: &[], class: None }],
    },
    // +++ +++ Main Street
    Scheme {
        confidence: 0.84,
        class: Street,
        scheme: &[Element { is: &[Alpha], not: &[Street, Intersection, StopWord], class: None }, Element { is: &[Street], not: &[Directional], class: None }],
    },
    // Main Street West
    Scheme {
        confidence: 0.88,
        class: Street,
        scheme: &[
            Element { is: &[Street], not: &[Directional], class: None },
            Element { is: &[Directional], not: &[Street, Intersection, EndTokenSingleCharacter], class: None },
        ],
    },
    // West Main Street
    Scheme {
        confidence: 0.88,
        class: Street,
        scheme: &[
            Element { is: &[Directional], not: &[Street, Intersection, EndTokenSingleCharacter], class: None },
            Element { is: &[Street], not: &[Directional], class: None },
        ],
    },
];

pub static VENUE: &[Scheme] = &[
    // University Hospital
    Scheme {
        confidence: 0.9,
        class: Venue,
        scheme: &[Element { is: &[Place, Venue], not: &[Street], class: None }, Element { is: &[Place, Venue], not: &[Street], class: None }],
    },
    // +++ Park
    Scheme {
        confidence: 0.7,
        class: Venue,
        scheme: &[Element { is: &[Alpha], not: &[Street, Intersection, StopWord], class: None }, Element { is: &[Place, Venue], not: &[Street], class: None }],
    },
    // Mt +++ Park
    Scheme {
        confidence: 0.8,
        class: Venue,
        scheme: &[Element { is: &[Place, Venue], not: &[Street], class: None }, Element { is: &[Place, Venue], not: &[], class: None }],
    },
    // Air & Space Museum
    Scheme {
        confidence: 0.8,
        class: Venue,
        scheme: &[
            Element { is: &[Alpha], not: &[Street, Intersection, StopWord], class: None },
            Element { is: &[StopWord], not: &[Street], class: None },
            Element { is: &[Place, Venue], not: &[], class: None },
        ],
    },
    // National Air & Space Museum
    Scheme {
        confidence: 0.8,
        class: Venue,
        scheme: &[Element { is: &[Alpha], not: &[Street, Intersection, StopWord], class: None }, Element { is: &[Place, Venue], not: &[], class: None }],
    },
    // Stop 10792
    Scheme {
        confidence: 0.8,
        class: Venue,
        scheme: &[Element { is: &[Place, Venue], not: &[Street, Intersection, StopWord], class: None }, Element { is: &[Numeric], not: &[], class: None }],
    },
    // University of Somewhere
    Scheme {
        confidence: 0.8,
        class: Venue,
        scheme: &[
            Element { is: &[Place, Venue], not: &[Street], class: None },
            Element { is: &[StopWord], not: &[Street], class: None },
            Element { is: &[Area], not: &[Street], class: None },
        ],
    },
    // Ecole Jules Vernes
    Scheme {
        confidence: 0.8,
        class: Venue,
        scheme: &[Element { is: &[Place, Venue], not: &[Street], class: None }, Element { is: &[Person], not: &[Street], class: None }],
    },
    // Donald W Reynolds Stadium
    // boost confidence slightly above street for "Donald W"
    Scheme {
        confidence: 0.82,
        class: Venue,
        scheme: &[Element { is: &[Person], not: &[Street], class: None }, Element { is: &[Place, Venue], not: &[Street], class: None }],
    },
    // ZAC du Pré
    Scheme {
        confidence: 0.8,
        class: Venue,
        scheme: &[Element { is: &[Place, Venue], not: &[Street], class: None }, Element { is: &[StreetName], not: &[Street], class: None }],
    },
    // ZAC de la Tuilerie
    Scheme {
        confidence: 0.8,
        class: Venue,
        scheme: &[
            Element { is: &[Place, Venue], not: &[Street], class: None },
            Element { is: &[StopWord], not: &[Street], class: None },
            Element { is: &[StreetName], not: &[Street], class: None },
        ],
    },
    // ZA Entraigues
    Scheme {
        confidence: 0.7,
        class: Venue,
        scheme: &[Element { is: &[Place, Venue], not: &[Street, StreetSuffix], class: None }, Element { is: &[Alpha], not: &[Street], class: None }],
    },
];

pub static INTERSECTION: &[Scheme] = &[
    // SW 6th & Pine
    Scheme {
        confidence: 1.0,
        class: MultiStreet,
        scheme: &[
            Element { is: &[Directional], not: &[Intersection, StreetSuffix], class: None },
            Element { is: &[Alpha, Numeric, Ordinal], not: &[Intersection, StreetSuffix], class: None },
            Element { is: &[Intersection], not: &[Street, StreetSuffix], class: None },
            Element { is: &[Alpha, Numeric, Ordinal], not: &[Intersection], class: None },
        ],
    },
    // Foo St and Bar St
    Scheme {
        confidence: 1.0,
        class: MultiStreet,
        scheme: &[
            Element { is: &[Alpha, Numeric, Ordinal], not: &[Intersection, StreetSuffix], class: Some((Street, 0.81)) },
            Element { is: &[Intersection], not: &[Street, StreetSuffix], class: None },
            Element { is: &[Alpha, Numeric, Ordinal], not: &[Intersection], class: Some((Street, 0.82)) },
        ],
    },
    // Foo and Bar St
    Scheme {
        confidence: 1.0,
        class: MultiStreet,
        scheme: &[
            Element { is: &[Alpha], not: &[Intersection, Street, StreetSuffix], class: Some((Street, 0.53)) },
            Element { is: &[Intersection], not: &[Street, StreetSuffix], class: None },
            Element { is: &[Alpha, Numeric, Ordinal], not: &[Intersection], class: None },
        ],
    },
    // Foo St and Bar
    Scheme {
        confidence: 1.0,
        class: MultiStreet,
        scheme: &[
            Element { is: &[Alpha, Numeric, Ordinal], not: &[Intersection], class: None },
            Element { is: &[Intersection], not: &[Street, StreetSuffix], class: None },
            Element { is: &[Alpha, Numeric, Ordinal], not: &[Intersection, Street], class: Some((Street, 0.56)) },
        ],
    },
    // Foo and Bar
    Scheme {
        confidence: 1.0,
        class: MultiStreet,
        scheme: &[
            Element { is: &[Alpha], not: &[Intersection, Street, StreetSuffix], class: Some((Street, 0.57)) },
            Element { is: &[Intersection], not: &[Street, StreetSuffix], class: None },
            Element { is: &[Alpha], not: &[Intersection, Street, StreetSuffix], class: Some((Street, 0.58)) },
        ],
    },
];

pub static SUBDIVISION: &[Scheme] = &[
    // 10 bis / 10 ter
    Scheme {
        confidence: 0.99,
        class: HouseNumber,
        scheme: &[
            Element { is: &[HouseNumber], not: &[Intersection], class: None },
            Element { is: &[Subdivision], not: &[Intersection, Punctuation], class: None },
        ],
    },
];

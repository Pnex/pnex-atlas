//! Functional tests ported from `pelias-parser/test/*.test.js` (the cases that the JS parser passes).

/// The (label, body) pairs of the first solution, or of all the solutions.
fn parse(input: &str) -> Vec<Vec<(String, String)>> {
    parser::parse(input).iter().map(|s| s.pairs.iter().map(|p| (p.label.clone(), p.body.clone())).collect()).collect()
}

fn check(input: &str, expected: &[(&str, &str)]) {
    let got = parse(input);
    let expected: Vec<(String, String)> = expected.iter().map(|(l, b)| (l.to_string(), b.to_string())).collect();
    assert_eq!(got.first(), Some(&expected), "{input}");
}

fn check_all(input: &str, expected: &[&[(&str, &str)]]) {
    let expected: Vec<Vec<(String, String)>> = expected.iter().map(|s| s.iter().map(|(l, b)| (l.to_string(), b.to_string())).collect()).collect();
    assert_eq!(parse(input), expected, "{input}");
}

#[test]
fn functional() {
    check("main pl", &[("street", "main pl")]);
    check("west main st", &[("street", "west main st")]);
    check("main st west", &[("street", "main st west")]);
    check("10th ave", &[("street", "10th ave")]);
    check("10 ave", &[("street", "10 ave")]);
    check("1 main pl", &[("housenumber", "1"), ("street", "main pl")]);
    check("100 10th ave", &[("housenumber", "100"), ("street", "10th ave")]);
    check("100 10 ave", &[("housenumber", "100"), ("street", "10 ave")]);
    check("1 north main blvd", &[("housenumber", "1"), ("street", "north main blvd")]);
    check("1 main blvd north", &[("housenumber", "1"), ("street", "main blvd north")]);
    check("30 west 26th street", &[("housenumber", "30"), ("street", "west 26th street")]);
    check("West 26th Street, New York, NYC, 10010", &[("street", "West 26th Street"), ("locality", "New York"), ("postcode", "10010")]);
    check("Portland Cafe Portland OR", &[("venue", "Portland Cafe"), ("locality", "Portland"), ("region", "OR")]);
    check("1 Foo St N", &[("housenumber", "1"), ("street", "Foo St")]);
    check("1 Foo St S", &[("housenumber", "1"), ("street", "Foo St")]);
    check("1 Foo St E", &[("housenumber", "1"), ("street", "Foo St")]);
    check("1 Foo St W", &[("housenumber", "1"), ("street", "Foo St")]);
    check("1 Foo St NW", &[("housenumber", "1"), ("street", "Foo St NW")]);
    check("1 Foo St NE", &[("housenumber", "1"), ("street", "Foo St NE")]);
    check("1 Foo St SW", &[("housenumber", "1"), ("street", "Foo St SW")]);
    check("1 Foo St SE", &[("housenumber", "1"), ("street", "Foo St SE")]);
    check_all("1 San Francisco", &[]);
    check_all("1 California", &[]);
    check_all("1 USA", &[]);
    check_all("1 San Francisco California", &[]);
    check_all("1 San Francisco USA", &[]);
    check_all("1 San Francisco California USA", &[]);
    check_all("1 California USA", &[]);
    check_all("1 90210", &[]);
    check_all("Apartment", &[]);
    check_all("Unit", &[]);
    check_all("Space", &[]);
    check("new south wales aus", &[("region", "new south wales"), ("country", "aus")]);
    check("jasper ga", &[("locality", "jasper"), ("region", "ga")]);
}

#[test]
fn address_usa() {
    check_all("wrigley field", &[&[("street", "wrigley field")], &[("venue", "wrigley field")], &[("locality", "field")]]);
    check("Martin Luther King Jr. Blvd.", &[("street", "Martin Luther King Jr. Blvd.")]);
    check("Martin Luther King Blvd.", &[("street", "Martin Luther King Blvd.")]);
    check("E Cesar Chavez St", &[("street", "E Cesar Chavez St")]);
    check("Riverbend Club Dr Se", &[("street", "Riverbend Club Dr Se")]);
    check("S Interstate 35", &[("street", "S Interstate 35")]);
    check("E William Cannon Dr", &[("street", "E William Cannon Dr")]);
    check("Branch Rd", &[("street", "Branch Rd")]);
    check("Manor Rd", &[("street", "Manor Rd")]);
    check("Fm 3009 TX", &[("street", "Fm 3009"), ("region", "TX")]);
    check("1900 SE A ST, SAN FRANCISCO", &[("housenumber", "1900"), ("street", "SE A ST"), ("locality", "SAN FRANCISCO")]);
    check("1900 SE F ST, SAN FRANCISCO", &[("housenumber", "1900"), ("street", "SE F ST"), ("locality", "SAN FRANCISCO")]);
    check("22024 main st, ca", &[("housenumber", "22024"), ("street", "main st"), ("region", "ca")]);
    check("90210", &[("postcode", "90210")]);
    check("90210, CA", &[("postcode", "90210"), ("region", "CA")]);
    check_all("90210 Foo", &[]);
    check("N FISKE AVE", &[("street", "N FISKE AVE")]);
    check("N FISKE AVE P", &[("street", "N FISKE AVE")]);
    check("N FISKE AVE Po", &[("street", "N FISKE AVE"), ("region", "Po")]);
    check("N FISKE AVE Por", &[("street", "N FISKE AVE"), ("region", "Por")]);
    check("N FISKE AVE Port", &[("street", "N FISKE AVE"), ("locality", "Port")]);
    check("N FISKE AVE Portl", &[("street", "N FISKE AVE")]);
    check("N FISKE AVE Portla", &[("street", "N FISKE AVE")]);
    check("N FISKE AVE Portlan", &[("street", "N FISKE AVE")]);
    check("N FISKE AVE Portland", &[("street", "N FISKE AVE"), ("locality", "Portland")]);
    check("N DWIGHT AVE Portland O", &[("street", "N DWIGHT AVE"), ("locality", "Portland")]);
    check("N DWIGHT AVE Portland Or", &[("street", "N DWIGHT AVE"), ("locality", "Portland"), ("region", "Or")]);
    check("N DWIGHT AVE Portland Ore", &[("street", "N DWIGHT AVE"), ("locality", "Portland")]);
    check("N DWIGHT AVE Portland Oreg", &[("street", "N DWIGHT AVE"), ("locality", "Portland")]);
    check("N DWIGHT AVE Portland Orego", &[("street", "N DWIGHT AVE"), ("locality", "Portland")]);
    check("N DWIGHT AVE Portland Oregon", &[("street", "N DWIGHT AVE"), ("locality", "Portland"), ("region", "Oregon")]);
    check("University of Hawaii", &[("venue", "University of Hawaii")]);
    check("University of Hawaii at Hilo", &[("venue", "University of Hawaii at Hilo")]);
    check("Highway 72", &[("street", "Highway 72")]);
    check("1210a Highway 10 W IA", &[("housenumber", "1210a"), ("street", "Highway 10 W"), ("region", "IA")]);
    check("1210a State Highway 10", &[("housenumber", "1210a"), ("street", "State Highway 10")]);
    check("1389a County Road 42 IA", &[("housenumber", "1389a"), ("street", "County Road 42"), ("region", "IA")]);
    check("9600 S Interstate 35 TX", &[("housenumber", "9600"), ("street", "S Interstate 35"), ("region", "TX")]);
    check("9600 Interstate 35 TX", &[("housenumber", "9600"), ("street", "Interstate 35"), ("region", "TX")]);
    check("Interstate 35", &[("street", "Interstate 35")]);
    check("Fm 3009, TX", &[("street", "Fm 3009"), ("region", "TX")]);
    check("CA 72", &[("street", "CA 72")]);
    check("1210a IA 10 W IA", &[("housenumber", "1210a"), ("street", "IA 10 W"), ("region", "IA")]);
    check("1210a California 10", &[("housenumber", "1210a"), ("street", "California 10")]);
    check("1389a IA 42 IA", &[("housenumber", "1389a"), ("street", "IA 42"), ("region", "IA")]);
    check("1111 MD 760, Lusby, MD, USA", &[("housenumber", "1111"), ("street", "MD 760"), ("locality", "Lusby"), ("region", "MD"), ("country", "USA")]);
    check("#6 Montague Terrace Brooklyn NY", &[("street", "Montague Terrace"), ("locality", "Brooklyn"), ("region", "NY")]);
    check("E Cesar Chavez St", &[("street", "E Cesar Chavez St")]);
    check("Riverbend Club Dr Se", &[("street", "Riverbend Club Dr Se")]);
    check("E William Cannon Dr", &[("street", "E William Cannon Dr")]);
    check_all(
        "3551 W. Hillsboro Blvd Deerfield Beach, FL 33442",
        &[&[("housenumber", "3551"), ("street", "W. Hillsboro Blvd"), ("locality", "Deerfield Beach"), ("region", "FL"), ("postcode", "33442")]],
    );
    check_all(
        "1384 Cambridge Beltway, Cambridge, MD 21613, USA",
        &[&[("housenumber", "1384"), ("street", "Cambridge Beltway"), ("locality", "Cambridge"), ("region", "MD"), ("postcode", "21613"), ("country", "USA")]],
    );
    check(
        "866 E 178th St, Bronx, NY 10460, USA",
        &[("housenumber", "866"), ("street", "E 178th St"), ("locality", "Bronx"), ("region", "NY"), ("postcode", "10460"), ("country", "USA")],
    );
    check(
        "866 E 178th St, Staten Island, NY 10460, USA",
        &[("housenumber", "866"), ("street", "E 178th St"), ("locality", "Staten Island"), ("region", "NY"), ("postcode", "10460"), ("country", "USA")],
    );
    check("12 main st, boston massachusetts", &[("housenumber", "12"), ("street", "main st"), ("locality", "boston"), ("region", "massachusetts")]);
    check("12 main st, boston ma", &[("housenumber", "12"), ("street", "main st"), ("locality", "boston"), ("region", "ma")]);
    check("Broadway, Manhattan", &[("street", "Broadway"), ("locality", "Manhattan")]);
    check("24 Broadway, Manhattan", &[("housenumber", "24"), ("street", "Broadway"), ("locality", "Manhattan")]);
    check("Broadway 24, Manhattan", &[("street", "Broadway"), ("housenumber", "24"), ("locality", "Manhattan")]);
    check("East Broadway, Manhattan", &[("street", "East Broadway"), ("locality", "Manhattan")]);
    check("24 East Broadway, Manhattan", &[("housenumber", "24"), ("street", "East Broadway"), ("locality", "Manhattan")]);
    check("West Broadway, Manhattan", &[("street", "West Broadway"), ("locality", "Manhattan")]);
    check("24 West Broadway, Manhattan", &[("housenumber", "24"), ("street", "West Broadway"), ("locality", "Manhattan")]);
    check("Jefferson Parish", &[("locality", "Jefferson")]);
    check("Mills County", &[("locality", "Mills")]);
    check("Main St Seattl", &[("street", "Main St")]);
    check("10 A Main Street", &[("housenumber", "10"), ("street", "A Main Street")]);
    check("Indianapolis, IN", &[("locality", "Indianapolis"), ("region", "IN")]);
    check(
        "1441 Brown Ave, Whiting, IN 46394",
        &[("housenumber", "1441"), ("street", "Brown Ave"), ("locality", "Whiting"), ("region", "IN"), ("postcode", "46394")],
    );
}

#[test]
fn address_fra() {
    check("Rue Montmartre", &[("street", "Rue Montmartre")]);
    check("123 Rue Montmartre, Paris", &[("housenumber", "123"), ("street", "Rue Montmartre"), ("locality", "Paris")]);
    check("Rue de Paris", &[("street", "Rue de Paris")]);
    check("Rue de la Paix", &[("street", "Rue de la Paix")]);
    check("Boulevard du Général Charles De Gaulle", &[("street", "Boulevard du Général Charles De Gaulle")]);
    check("11 Boulevard Saint Germains", &[("housenumber", "11"), ("street", "Boulevard Saint Germains")]);
    check("Rue Saint Anne", &[("street", "Rue Saint Anne")]);
    check("Boulevard Charles De Gaulle", &[("street", "Boulevard Charles De Gaulle")]);
    check("Allée Victor Hugo", &[("street", "Allée Victor Hugo")]);
    check("Avenue Aristide Briand", &[("street", "Avenue Aristide Briand")]);
    check("Rue Henri Barbusse Paris France", &[("street", "Rue Henri Barbusse"), ("locality", "Paris"), ("country", "France")]);
    check("Rue du Général Leclerc Dunkerque France", &[("street", "Rue du Général Leclerc"), ("locality", "Dunkerque"), ("country", "France")]);
    check("Avenue de Sainte Rose de Lima", &[("street", "Avenue de Sainte Rose de Lima")]);
    check("Rue du Capitaine Galinat Marseille France", &[("street", "Rue du Capitaine Galinat"), ("locality", "Marseille"), ("country", "France")]);
    check("Rue Jean Baptiste Clément", &[("street", "Rue Jean Baptiste Clément")]);
    check("Mery Sur Oise", &[("locality", "Mery Sur Oise")]);
    check("Méry Sur Oise", &[("locality", "Méry Sur Oise")]);
    check("Méry-Sur-Oise", &[("locality", "Méry-Sur-Oise")]);
    check("Mery-Sur-Oise", &[("locality", "Mery-Sur-Oise")]);
    check(
        "4 Cité Du Cardinal Lemoine 75005 Paris",
        &[("housenumber", "4"), ("street", "Cité Du Cardinal Lemoine"), ("postcode", "75005"), ("locality", "Paris")],
    );
    check("32 Rue Du 4 Septembre", &[("housenumber", "32"), ("street", "Rue Du 4 Septembre")]);
    check("12 Cité Roland Garros", &[("housenumber", "12"), ("street", "Cité Roland Garros")]);
    check("Rue de l'Amiral Galache, Toulouse", &[("street", "Rue de l'Amiral Galache"), ("locality", "Toulouse")]);
    check("Rue de l'Inspecteur Alles Paris", &[("street", "Rue de l'Inspecteur Alles"), ("locality", "Paris")]);
    check("Rue de l'Empereur Julien Paris", &[("street", "Rue de l'Empereur Julien"), ("locality", "Paris")]);
    check("Rue de l'Adjudant Réau Paris", &[("street", "Rue de l'Adjudant Réau"), ("locality", "Paris")]);
    check("10 Boulevard Saint-Germains Paris", &[("housenumber", "10"), ("street", "Boulevard Saint-Germains"), ("locality", "Paris")]);
    check("Paris 75000, France", &[("locality", "Paris"), ("postcode", "75000"), ("country", "France")]);
    check("Esplanade de la Liberté", &[("street", "Esplanade de la Liberté")]);
    check("Esplanade du Géneral de Gaulle", &[("street", "Esplanade du Géneral de Gaulle")]);
    check("Esplanade Méditerranée", &[("street", "Esplanade Méditerranée")]);
    check(
        "1 bis Av. Amélie, 92320 Châtillon, France",
        &[("housenumber", "1 bis"), ("street", "Av. Amélie"), ("postcode", "92320"), ("locality", "Châtillon"), ("country", "France")],
    );
    check(
        "1 ter Av. Amélie, 92320 Châtillon, France",
        &[("housenumber", "1 ter"), ("street", "Av. Amélie"), ("postcode", "92320"), ("locality", "Châtillon"), ("country", "France")],
    );
    check(
        "1 bis Rue Ballainvilliers 63000 Clermont-Ferrand",
        &[("housenumber", "1 bis"), ("street", "Rue Ballainvilliers"), ("postcode", "63000"), ("locality", "Clermont-Ferrand")],
    );
}

#[test]
fn address_deu() {
    check("Am Falkpl. 5, 10437 Berlin", &[("street", "Am Falkpl."), ("housenumber", "5"), ("postcode", "10437"), ("locality", "Berlin")]);
    check("Am Nordkanal 11, 47877 Willich", &[("street", "Am Nordkanal"), ("housenumber", "11"), ("postcode", "47877"), ("locality", "Willich")]);
    check("Am Bürgerpark 15-18, 13156, Berlin", &[("street", "Am Bürgerpark"), ("housenumber", "15-18"), ("postcode", "13156"), ("locality", "Berlin")]);
    check(
        "Kaschk Bar, Linienstraße 40 10119 Berlin",
        &[("venue", "Kaschk Bar"), ("street", "Linienstraße"), ("housenumber", "40"), ("postcode", "10119"), ("locality", "Berlin")],
    );
    check("Genter Straße 16a, Munich, Germany", &[("street", "Genter Straße"), ("housenumber", "16a"), ("locality", "Munich"), ("country", "Germany")]);
    check("Esplanade, Berlin", &[("street", "Esplanade"), ("locality", "Berlin")]);
    check("Esplanade 17, Berlin", &[("street", "Esplanade"), ("housenumber", "17"), ("locality", "Berlin")]);
    check("17 Esplanade, Berlin", &[("housenumber", "17"), ("street", "Esplanade"), ("locality", "Berlin")]);
    check("Königsallee Düsseldorf", &[("street", "Königsallee"), ("locality", "Düsseldorf")]);
    check("Rathausplatz", &[("street", "Rathausplatz")]);
    check("Plutoweg", &[("street", "Plutoweg")]);
    check("Dorfstrasse", &[("street", "Dorfstrasse")]);
    check("Eberswalder Straße 100 104", &[("street", "Eberswalder Straße"), ("housenumber", "100")]);
    check("25 Straße 50", &[("street", "25 Straße"), ("housenumber", "50")]);
    check("25 Straße, 50", &[("street", "25 Straße"), ("housenumber", "50")]);
    check("25 Strada 50", &[("street", "25 Strada"), ("housenumber", "50")]);
    check("25 Strada, 50", &[("street", "25 Strada"), ("housenumber", "50")]);
}

#[test]
fn address_nld() {
    check("Julianastraat, Heel", &[("street", "Julianastraat"), ("locality", "Heel")]);
    check("Lindenlaan, Sint Odilienberg", &[("street", "Lindenlaan"), ("locality", "Sint Odilienberg")]);
    check("Bosserdijk, Hoogland", &[("street", "Bosserdijk"), ("locality", "Hoogland")]);
    check("Rubicondreef, Utrecht", &[("street", "Rubicondreef"), ("locality", "Utrecht")]);
    check("St Ludgerusstraat, Utrecht", &[("street", "Ludgerusstraat"), ("locality", "Utrecht")]);
    check("Lange Groenendaal, Gouda", &[("street", "Lange Groenendaal"), ("locality", "Gouda")]);
    check("Achter Clarenburg, Utrecht", &[("street", "Achter Clarenburg"), ("locality", "Utrecht")]);
    check_all("Rozenburg", &[&[("locality", "Rozenburg")], &[("street", "Rozenburg")]]);
    check_all("Bloemendaal", &[&[("locality", "Bloemendaal")], &[("street", "Bloemendaal")]]);
    check("Brinkstraat 87, 7512EC, Enschede", &[("street", "Brinkstraat"), ("housenumber", "87"), ("postcode", "7512EC"), ("locality", "Enschede")]);
    check("Blekerssngl, Gouda", &[("street", "Blekerssngl"), ("locality", "Gouda")]);
    check("Weerdsingel O.Z., Utrecht", &[("street", "Weerdsingel O.Z."), ("locality", "Utrecht")]);
    check("Oranjelaan Westzijde 41, Puttershoek", &[("street", "Oranjelaan Westzijde"), ("housenumber", "41"), ("locality", "Puttershoek")]);
    check("Rembrandtplein, Amsterdam", &[("street", "Rembrandtplein"), ("locality", "Amsterdam")]);
    check("Korte Tiendeweg, Gouda", &[("street", "Korte Tiendeweg"), ("locality", "Gouda")]);
    check("Burgemeester Martenssingel, Gouda", &[("street", "Burgemeester Martenssingel"), ("locality", "Gouda")]);
    check("Agorabaan, Lelystad", &[("street", "Agorabaan"), ("locality", "Lelystad")]);
    check("1234AB, Amsterdam", &[("postcode", "1234AB"), ("locality", "Amsterdam")]);
    check("Haarlemmerdijk 12, 1234ST, Amsterdam", &[("street", "Haarlemmerdijk"), ("housenumber", "12"), ("postcode", "1234ST"), ("locality", "Amsterdam")]);
    check("1234SA, Amsterdam", &[("locality", "Amsterdam")]);
    check("Haarlemmerdijk 12, 1234SS, Amsterdam", &[("street", "Haarlemmerdijk"), ("housenumber", "12"), ("locality", "Amsterdam")]);
    check("Haarlemmerdijk 12, 0123AB, Amsterdam", &[("street", "Haarlemmerdijk"), ("housenumber", "12"), ("locality", "Amsterdam")]);
}

#[test]
fn address_esp() {
    check("Carrer d'Aragó 155 08011 Barcelona", &[("street", "Carrer d'Aragó"), ("housenumber", "155"), ("postcode", "08011"), ("locality", "Barcelona")]);
    check("Calle Principal 20 B", &[("street", "Calle Principal"), ("housenumber", "20")]);
    check("Calle Principal 20 Barcelona", &[("street", "Calle Principal"), ("housenumber", "20"), ("locality", "Barcelona")]);
}

#[test]
fn address_gbr() {
    check("Rushendon Furlong", &[("street", "Rushendon Furlong")]);
    check("Broadway Market, London", &[("street", "Broadway Market"), ("locality", "London")]);
    check("24-28 Broadway Market, London", &[("housenumber", "24-28"), ("street", "Broadway Market"), ("locality", "London")]);
}

#[test]
fn address_pol() {
    check("Szewska 6, Kraków", &[("street", "Szewska"), ("housenumber", "6"), ("locality", "Kraków")]);
    check("aleja Wojska Polskiego 178", &[("street", "aleja Wojska Polskiego"), ("housenumber", "178")]);
    check("aleja 29 listopada 11", &[("street", "aleja 29 listopada"), ("housenumber", "11")]);
    check("aleja Wojska 178", &[("street", "aleja Wojska"), ("housenumber", "178")]);
    check("Ulica Strzelecka 12, Nowy Sącz", &[("street", "Ulica Strzelecka"), ("housenumber", "12"), ("locality", "Nowy Sącz")]);
    check("Żorska 11, 47-400", &[("street", "Żorska"), ("housenumber", "11"), ("postcode", "47-400")]);
}

#[test]
fn intersection() {
    check("Main St & Second Ave", &[("street", "Main St"), ("street", "Second Ave")]);
    check("Main St @ Second Ave", &[("street", "Main St"), ("street", "Second Ave")]);
    check("Main St and Second Ave", &[("street", "Main St"), ("street", "Second Ave")]);
    check("12th Avenue and California Street", &[("street", "12th Avenue"), ("street", "California Street")]);
    check("15th Avenue and Fulton Street", &[("street", "15th Avenue"), ("street", "Fulton Street")]);
    check("17th Avenue & Anza Street", &[("street", "17th Avenue"), ("street", "Anza Street")]);
    check("Gleimstraße an der ecke von Schönhauser Allee", &[("street", "Gleimstraße"), ("street", "Schönhauser Allee")]);
    check("Gleimstraße und Schönhauserallee", &[("street", "Gleimstraße"), ("street", "Schönhauserallee")]);
    check_all("& b", &[]);
    check_all("@ b", &[]);
    check_all("at b", &[]);
    check_all("a &", &[]);
    check_all("a @", &[]);
    check_all("a at", &[]);
    check_all("& street", &[]);
    check_all("@ street", &[]);
    check_all("carrer &", &[]);
    check_all("carrer @", &[]);
    check("at street", &[("street", "at street")]);
    check("corner street", &[("street", "corner street")]);
    check("carrer en", &[("street", "carrer en")]);
    check("carrer con", &[("street", "carrer con")]);
    check("foo & bar", &[("street", "foo"), ("street", "bar")]);
    check("foo and bar", &[("street", "foo"), ("street", "bar")]);
    check("foo at bar", &[("street", "foo"), ("street", "bar")]);
    check("foo @ bar", &[("street", "foo"), ("street", "bar")]);
    check("main st & side ave", &[("street", "main st"), ("street", "side ave")]);
    check("main st & side", &[("street", "main st"), ("street", "side")]);
    check("main & side ave", &[("street", "main"), ("street", "side ave")]);
    check("main & side", &[("street", "main"), ("street", "side")]);
    check("1st st & 2nd ave", &[("street", "1st st"), ("street", "2nd ave")]);
    check("1st st & 2nd", &[("street", "1st st"), ("street", "2nd")]);
    check("1st & 2nd ave", &[("street", "1st"), ("street", "2nd ave")]);
    check("1st & 2nd", &[("street", "1st"), ("street", "2nd")]);
    check("1 st & 2 ave", &[("street", "1 st"), ("street", "2 ave")]);
    check("1 st & 2", &[("street", "1 st"), ("street", "2")]);
    check("1 & 2 ave", &[("street", "1"), ("street", "2 ave")]);
    check("1 & 2", &[("street", "1"), ("street", "2")]);
    check("SW 6th & Pine", &[("street", "SW 6th"), ("street", "Pine")]);
    check("9th and Lambert", &[("street", "9th"), ("street", "Lambert")]);
    check("filbert & 32nd", &[("street", "filbert"), ("street", "32nd")]);
    check("national air and space museum", &[("venue", "national air and space museum")]);
    check(
        "Oak St At 16th St, Paso Robles, CA 93446, USA",
        &[("street", "Oak St"), ("street", "16th St"), ("locality", "Paso Robles"), ("region", "CA"), ("postcode", "93446"), ("country", "USA")],
    );
    check(
        "N State St At E Grand Ave, Chicago, IL 60654, USA",
        &[("street", "N State St"), ("street", "E Grand Ave"), ("locality", "Chicago"), ("region", "IL"), ("postcode", "60654"), ("country", "USA")],
    );
    check(
        "E Illinois St At N State St, Chicago, IL 60611, USA",
        &[("street", "E Illinois St"), ("street", "N State St"), ("locality", "Chicago"), ("region", "IL"), ("postcode", "60611"), ("country", "USA")],
    );
    check(
        "112th St E At 17th St Sw, Puyallup, WA 98373, USA",
        &[("street", "112th St E"), ("street", "17th St Sw"), ("locality", "Puyallup"), ("region", "WA"), ("postcode", "98373"), ("country", "USA")],
    );
    check(
        "Sw 152nd Ave At Sw 280th St, Naranja, FL 33032, USA",
        &[("street", "Sw 152nd Ave"), ("street", "Sw 280th St"), ("locality", "Naranja"), ("region", "FL"), ("postcode", "33032"), ("country", "USA")],
    );
    check(
        "Stonecroft Blvd At Westfields Blvd, Chantilly, VA 20152, USA",
        &[("street", "Stonecroft Blvd"), ("street", "Westfields Blvd"), ("locality", "Chantilly"), ("region", "VA"), ("postcode", "20152"), ("country", "USA")],
    );
    check(
        "Hennepin Ave At S 3rd St, Minneapolis, MN 55401, USA",
        &[("street", "Hennepin Ave"), ("street", "S 3rd St"), ("locality", "Minneapolis"), ("region", "MN"), ("postcode", "55401"), ("country", "USA")],
    );
    check(
        "Sylvester Hwy At Branch Rd, Albany, GA 31705, USA",
        &[("street", "Sylvester Hwy"), ("street", "Branch Rd"), ("locality", "Albany"), ("region", "GA"), ("postcode", "31705"), ("country", "USA")],
    );
    check(
        "E Riverside Dr At Montopolis Dr, Austin, TX 78741, USA",
        &[("street", "E Riverside Dr"), ("street", "Montopolis Dr"), ("locality", "Austin"), ("region", "TX"), ("postcode", "78741"), ("country", "USA")],
    );
    check(
        "E Riverside Dr At Wickersham Ln, Austin, TX 78741, USA",
        &[("street", "E Riverside Dr"), ("street", "Wickersham Ln"), ("locality", "Austin"), ("region", "TX"), ("postcode", "78741"), ("country", "USA")],
    );
    check(
        "Red River St At E Cesar Chavez St, Austin, TX 78701, USA",
        &[("street", "Red River St"), ("street", "E Cesar Chavez St"), ("locality", "Austin"), ("region", "TX"), ("postcode", "78701"), ("country", "USA")],
    );
    check(
        "N Wells St At W Division St, Chicago, IL 60610, USA",
        &[("street", "N Wells St"), ("street", "W Division St"), ("locality", "Chicago"), ("region", "IL"), ("postcode", "60610"), ("country", "USA")],
    );
    check(
        "Wiederstein Rd At Fm 3009, Schertz, TX 78154, USA",
        &[("street", "Wiederstein Rd"), ("street", "Fm 3009"), ("locality", "Schertz"), ("region", "TX"), ("postcode", "78154"), ("country", "USA")],
    );
    check(
        "Kingston Pike At Granite Dr, Circleville, OH 43113, USA",
        &[("street", "Kingston Pike"), ("street", "Granite Dr"), ("locality", "Circleville"), ("region", "OH"), ("postcode", "43113"), ("country", "USA")],
    );
    check(
        "Manor Rd At Airport Blvd, Austin, TX 78722, USA",
        &[("street", "Manor Rd"), ("street", "Airport Blvd"), ("locality", "Austin"), ("region", "TX"), ("postcode", "78722"), ("country", "USA")],
    );
    check(
        "S Interstate 35 At E William Cannon Dr, Austin, TX 78744, USA",
        &[
            ("street", "S Interstate 35"),
            ("street", "E William Cannon Dr"),
            ("locality", "Austin"),
            ("region", "TX"),
            ("postcode", "78744"),
            ("country", "USA"),
        ],
    );
    check(
        "E Riverside Dr At Burton Dr, Austin, TX 78741, USA",
        &[("street", "E Riverside Dr"), ("street", "Burton Dr"), ("locality", "Austin"), ("region", "TX"), ("postcode", "78741"), ("country", "USA")],
    );
    check(
        "Napier Field Rd At Scott Rd, Dothan, AL 36303, USA",
        &[("street", "Napier Field Rd"), ("street", "Scott Rd"), ("locality", "Dothan"), ("region", "AL"), ("postcode", "36303"), ("country", "USA")],
    );
    check(
        "16th St At H St, Sacramento, CA 95814, USA",
        &[("street", "16th St"), ("street", "H St"), ("locality", "Sacramento"), ("region", "CA"), ("postcode", "95814"), ("country", "USA")],
    );
    check(
        "N Halsted St At W Lake St, Chicago, IL 60661, USA",
        &[("street", "N Halsted St"), ("street", "W Lake St"), ("locality", "Chicago"), ("region", "IL"), ("postcode", "60661"), ("country", "USA")],
    );
    check(
        "College Park Dr At Gosling Rd, Conroe, TX 77384, USA",
        &[("street", "College Park Dr"), ("street", "Gosling Rd"), ("locality", "Conroe"), ("region", "TX"), ("postcode", "77384"), ("country", "USA")],
    );
    check(
        "Hall Ave At N Cherry St, Wallingford, CT 06492, USA",
        &[("street", "Hall Ave"), ("street", "N Cherry St"), ("locality", "Wallingford"), ("region", "CT"), ("postcode", "06492"), ("country", "USA")],
    );
    check(
        "Pinemont Dr At N Shepherd Dr, Houston, TX 77018, USA",
        &[("street", "Pinemont Dr"), ("street", "N Shepherd Dr"), ("locality", "Houston"), ("region", "TX"), ("postcode", "77018"), ("country", "USA")],
    );
}

#[test]
fn venue_usa() {
    check("Air & Space Museum Washington DC", &[("venue", "Air & Space Museum"), ("locality", "Washington"), ("region", "DC")]);
    check("Empire State Building NYC", &[("venue", "Empire State Building"), ("locality", "NYC")]);
    check("Donald W Reynolds Stadium", &[("venue", "Donald W Reynolds Stadium")]);
    check("Donald W. Reynolds Stadium", &[("venue", "Donald W. Reynolds Stadium")]);
    check("Universal Studios Japan", &[("venue", "Universal Studios"), ("country", "Japan")]);
    check("philadelphia museum of art", &[("venue", "philadelphia museum of art")]);
}

#[test]
fn place_fra() {
    check("École Paul Valéry Montpellier", &[("venue", "École Paul Valéry"), ("locality", "Montpellier")]);
    check("Université de Montpellier", &[("venue", "Université de Montpellier")]);
    check("École Jules Vernes Villetaneuse", &[("venue", "École Jules Vernes"), ("locality", "Villetaneuse")]);
    check("ZAC de la Tuilerie, Villars-les-Dombes, France", &[("venue", "ZAC de la Tuilerie"), ("locality", "Villars-les-Dombes"), ("country", "France")]);
    check("Bibliothèque François Mitterrand Paris", &[("venue", "Bibliothèque François Mitterrand"), ("locality", "Paris")]);
    check("ZI les grasses Péronnas", &[("venue", "ZI les grasses"), ("locality", "Péronnas")]);
    check("ZAC du Pré Polliat", &[("venue", "ZAC du Pré"), ("locality", "Polliat")]);
    check("ZAC sous la Combe Lavancia-Epercy", &[("venue", "ZAC sous la Combe"), ("locality", "Lavancia-Epercy")]);
    check("ZA Entraigues Embrun", &[("venue", "ZA Entraigues"), ("locality", "Embrun")]);
    check("Place Sohier Vervins", &[("street", "Place Sohier"), ("locality", "Vervins")]);
    check("CC des Fours à Chaux Montluçon", &[("street", "CC des Fours à Chaux"), ("locality", "Montluçon")]);
    check("Parc Des Clots Upie", &[("street", "Parc Des Clots"), ("locality", "Upie")]);
    check("ZAC du centre Bourg Saint-Sébastien-De-Morsent", &[("street", "ZAC du centre"), ("locality", "Saint-Sébastien-De-Morsent")]);
}

#[test]
fn compound_street() {
    check("Foostraße", &[("street", "Foostraße")]);
    check("Foostraße Rd", &[("street", "Foostraße")]);
    check("foo st and", &[("street", "foo st")]);
    check("Foostraße 1", &[("street", "Foostraße"), ("housenumber", "1")]);
}

/// Not in pelias/parser: the open issues of `pelias/parser`.
#[test]
fn open_issues() {
    // pelias/parser#152
    check("grolmanstrasse 51, charlottenburg, berlin", &[("street", "grolmanstrasse"), ("housenumber", "51"), ("locality", "berlin")]);
    check("hamburger str 2, brandenburg", &[("street", "hamburger str"), ("housenumber", "2"), ("locality", "brandenburg")]);
}

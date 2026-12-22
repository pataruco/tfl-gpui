# OpenStreetMap data

`routes.json` is an extract of [OpenStreetMap](https://www.openstreetmap.org) data: every
`route=subway` relation tagged `network=London Underground`, and every `route=train` relation
whose `ref` is the Elizabeth line or a London Overground line (`Elizabeth`, `Liberty`, `Lioness`,
`Mildmay`, `Suffragette`, `Weaver`, `Windrush`), trimmed to each route's track ways and stops. It is © OpenStreetMap contributors and available under the
[Open Database License (ODbL) 1.0](https://opendatacommons.org/licenses/odbl/1-0/); see
<https://www.openstreetmap.org/copyright>.

`../network.json` contains track geometry derived from this extract, so it is a Derivative Database
under the ODbL and is also made available under the ODbL 1.0. The app credits OpenStreetMap in its
status bar.

The code in this repository is MIT-licensed; that licence does not cover this data.

Refresh it with `cargo run -p tube_core --bin build_network -- --refresh-osm`, which prints which
routes were added, edited or removed.

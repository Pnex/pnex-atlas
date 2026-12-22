// The map of the Search and Directions Tools (docs/architecture/ui.md): MapLibre GL 6.10 with the Basemap of this
// server. If that Service is off or has no style, the public OpenFreeMap basemap (OpenStreetMap data, no key). The style follows the theme of the page.
import * as maplibregl from './maplibre-gl.mjs';

const own = await fetch('/basemap/catalog.json').then((r) => (r.ok ? r.json() : {})).then((c) => c.styles || []).catch(() => []);
const style = () => {
  const theme = document.documentElement.getAttribute('data-theme') === 'dark' ? 'dark' : 'light';
  const lang = (localStorage.getItem('pnex.locale') || navigator.language).slice(0, 2);
  const name = [`${theme}-${lang}`, `${theme}-en`, theme].find((n) => own.includes(n));
  return name ? `${location.origin}/basemap/styles/${name}.json` : `https://tiles.openfreemap.org/styles/${theme === 'dark' ? 'dark' : 'positron'}`;
};
const empty = { type: 'FeatureCollection', features: [] };
const dot = (color, radius) => ({ 'circle-radius': radius, 'circle-color': color, 'circle-stroke-color': '#ffffff', 'circle-stroke-width': 2 });

// Mounts the map in the element `id`. A click on the map gives its point to `onPick(lat, lon)`.
export function mount(id, lat, lon, onPick) {
  const map = new maplibregl.Map({ container: id, center: [lon, lat], zoom: 15, style: style(), attributionControl: { compact: true } });
  map.last = { features: empty, point: empty };
  // A new style deletes the layers of the Features: add them again after each style.
  map.on('style.load', () => {
    map.addSource('features', { type: 'geojson', data: map.last.features });
    map.addSource('point', { type: 'geojson', data: map.last.point });
    map.addLayer({ id: 'lines', type: 'line', source: 'features', filter: ['==', ['geometry-type'], 'LineString'], layout: { 'line-cap': 'round', 'line-join': 'round' }, paint: { 'line-color': '#0e7c9c', 'line-width': 5 } });
    map.addLayer({ id: 'features', type: 'circle', source: 'features', filter: ['==', ['geometry-type'], 'Point'], paint: dot('#0e7c9c', 6) });
    map.addLayer({ id: 'point', type: 'circle', source: 'point', paint: dot('#e5482d', 7) });
  });
  map.addControl(new maplibregl.NavigationControl({ showCompass: false }));
  map.on('click', (e) => onPick(e.lngLat.lat, e.lngLat.lng));
  const popup = new maplibregl.Popup({ closeButton: false, closeOnClick: false });
  map.on('mousemove', 'features', (e) => {
    map.getCanvas().style.cursor = 'pointer';
    const { label } = e.features[0].properties;
    if (label) popup.setLngLat(e.features[0].geometry.coordinates).setText(label).addTo(map);
  });
  map.on('mouseleave', 'features', () => {
    map.getCanvas().style.cursor = '';
    popup.remove();
  });
  new MutationObserver(() => map.setStyle(style())).observe(document.documentElement, {
    attributes: true,
    attributeFilter: ['data-theme'],
  });
  return map;
}

// Shows the Features of a Pelias response and the asked point (`lat` null: no point), then fits the view.
export function show(map, body, lat, lon) {
  const features = (body && body.features) || [];
  map.last = {
    features: { type: 'FeatureCollection', features },
    point: lat === null ? empty : { type: 'Feature', geometry: { type: 'Point', coordinates: [lon, lat] }, properties: {} },
  };
  if (map.getSource('features')) {
    map.getSource('features').setData(map.last.features);
    map.getSource('point').setData(map.last.point);
  }
  const coords = features.flatMap((f) => (f.geometry.type === 'LineString' ? f.geometry.coordinates : [f.geometry.coordinates]));
  if (lat !== null) coords.push([lon, lat]);
  if (coords.length === 1) map.easeTo({ center: coords[0], zoom: Math.max(map.getZoom(), 15) });
  if (coords.length > 1) {
    const b = coords.reduce((b, c) => b.extend(c), new maplibregl.LngLatBounds(coords[0], coords[0]));
    map.fitBounds(b, { padding: 48, maxZoom: 18 });
  }
}

// The map of the Search and Directions Tools (docs/architecture/ui.md): MapLibre GL 6.10 with the Basemap of this
// server. If that Service is off or has no style, the public OpenFreeMap basemap (OpenStreetMap data, no key). The style follows the theme of the page.
import * as maplibregl from './maplibre-gl.mjs';

const catalog = await fetch('/basemap/catalog.json').then((r) => (r.ok ? r.json() : {})).catch(() => ({}));
const own = catalog.styles || [];
const style = () => {
  const theme = document.documentElement.getAttribute('data-theme') === 'dark' ? 'dark' : 'light';
  const lang = (localStorage.getItem('pnex.locale') || navigator.language).slice(0, 2);
  const name = [`${theme}-${lang}`, `${theme}-en`, theme].find((n) => own.includes(n));
  return name ? `${location.origin}/basemap/styles/${name}.json` : `https://tiles.openfreemap.org/styles/${theme === 'dark' ? 'dark' : 'positron'}`;
};
const empty = { type: 'FeatureCollection', features: [] };
const dot = (color, radius) => ({ 'circle-radius': radius, 'circle-color': color, 'circle-stroke-color': '#ffffff', 'circle-stroke-width': 2 });

// The view from the side: the buildings, and the mountains if the Basemap has the relief.
function set3d(map, on) {
  map.is3d = on;
  map.setTerrain(on && map.getSource('terrain') ? { source: 'terrain', exaggeration: 1.2 } : null);
}

class Button3d {
  onAdd(map) {
    const button = document.createElement('button');
    Object.assign(button, { type: 'button', textContent: '3D' });
    button.style.cssText = 'font-weight:600;color:#16212b';
    button.setAttribute('aria-pressed', 'false');
    button.onclick = () => {
      set3d(map, !map.is3d);
      button.setAttribute('aria-pressed', String(map.is3d));
      button.style.color = map.is3d ? '#0e7c9c' : '#16212b';
      map.easeTo({ pitch: map.is3d ? 65 : 0, bearing: map.is3d ? map.getBearing() : 0 });
    };
    this.box = document.createElement('div');
    this.box.className = 'maplibregl-ctrl maplibregl-ctrl-group';
    this.box.append(button);
    return this.box;
  }
  onRemove() {
    this.box.remove();
  }
}

// Mounts the map in the element `id`. A click on the map gives its point to `onPick(lat, lon, route)`. `route` is null if
// the click is not on an alternative route.
export function mount(id, lat, lon, onPick) {
  const map = new maplibregl.Map({ container: id, center: [lon, lat], zoom: 15, style: style(), maxPitch: 80, attributionControl: { compact: true } });
  map.last = { features: empty, point: empty };
  // A new style deletes the layers of the Features: add them again after each style.
  map.on('style.load', () => {
    if (catalog.relief) {
      // MapLibre asks for one source for the shadows and another one for the ground in 3D.
      const relief = { type: 'raster-dem', url: `${location.origin}/basemap/relief.json`, encoding: 'terrarium', tileSize: 512 };
      map.addSource('relief', relief);
      map.addSource('terrain', relief);
      const dark = document.documentElement.getAttribute('data-theme') === 'dark';
      const layers = map.getStyle().layers;
      // Below the water and the roads.
      const above = (layers.find((l) => l.id.startsWith('water') && l.type === 'fill') || layers.find((l) => l.type === 'line') || {}).id;
      if (!dark) {
        const heights = [0, 'rgba(203,222,178,0)', 250, 'rgba(203,222,178,0.35)', 700, 'rgba(186,212,160,0.8)', 1400, 'rgba(160,190,136,0.85)', 1900, 'rgba(205,196,158,0.85)', 2500, 'rgba(196,178,155,0.9)', 2900, 'rgba(232,232,234,0.95)', 3400, '#ffffff'];
        map.addLayer({ id: 'heights', type: 'color-relief', source: 'relief', paint: { 'color-relief-color': ['interpolate', ['linear'], ['elevation'], ...heights] } }, above);
      }
      const shade = dark ? { 'hillshade-exaggeration': 0.5, 'hillshade-shadow-color': '#05080c', 'hillshade-highlight-color': '#5d6f80', 'hillshade-accent-color': '#0b1118' } : { 'hillshade-exaggeration': ['interpolate', ['linear'], ['zoom'], 6, 0.15, 12, 0.45], 'hillshade-shadow-color': '#4a5a78', 'hillshade-highlight-color': '#fffaf0', 'hillshade-accent-color': '#6b7a90' };
      map.addLayer({ id: 'hillshade', type: 'hillshade', source: 'relief', paint: shade }, above);
    }
    map.setSky({ 'sky-color': '#7fb2dd', 'horizon-color': '#e8f1f8', 'fog-color': '#e8f1f8', 'sky-horizon-blend': 0.6, 'horizon-fog-blend': 0.6, 'fog-ground-blend': 0.85 });
    set3d(map, map.is3d);
    map.addSource('features', { type: 'geojson', data: map.last.features });
    map.addSource('point', { type: 'geojson', data: map.last.point });
    // The alternative routes are below the selected one.
    const other = ['to-boolean', ['get', 'other']];
    map.addLayer({ id: 'others-edge', type: 'line', source: 'features', filter: ['all', ['==', ['geometry-type'], 'LineString'], other], layout: { 'line-cap': 'round', 'line-join': 'round' }, paint: { 'line-color': '#4f7f91', 'line-width': 8 } });
    map.addLayer({ id: 'others', type: 'line', source: 'features', filter: ['all', ['==', ['geometry-type'], 'LineString'], other], layout: { 'line-cap': 'round', 'line-join': 'round' }, paint: { 'line-color': '#a9d3e0', 'line-width': 5 } });
    map.addLayer({ id: 'lines-edge', type: 'line', source: 'features', filter: ['all', ['==', ['geometry-type'], 'LineString'], ['!', other]], layout: { 'line-cap': 'round', 'line-join': 'round' }, paint: { 'line-color': '#ffffff', 'line-width': 9 } });
    map.addLayer({ id: 'lines', type: 'line', source: 'features', filter: ['all', ['==', ['geometry-type'], 'LineString'], ['!', other]], layout: { 'line-cap': 'round', 'line-join': 'round' }, paint: { 'line-color': '#0e7c9c', 'line-width': 5 } });
    map.addLayer({ id: 'features', type: 'circle', source: 'features', filter: ['==', ['geometry-type'], 'Point'], paint: dot('#0e7c9c', 6) });
    map.addLayer({ id: 'point', type: 'circle', source: 'point', paint: dot('#e5482d', 7) });
  });
  map.addControl(new maplibregl.NavigationControl({ visualizePitch: true }));
  map.addControl(new Button3d());
  map.addControl(new maplibregl.ScaleControl());
  map.on('click', ({ lngLat, point: { x, y } }) => {
    const near = map.getLayer('others') ? map.queryRenderedFeatures([[x - 5, y - 5], [x + 5, y + 5]], { layers: ['others', 'lines'] }) : [];
    const route = near[0]?.layer.id === 'others' ? near[0].properties.route : null;
    onPick(lngLat.lat, lngLat.lng, route);
  });
  map.on('mousemove', 'others', () => (map.getCanvas().style.cursor = 'pointer'));
  map.on('mouseleave', 'others', () => (map.getCanvas().style.cursor = ''));
  // MapLibre keeps the height 0 for the center until the next move, if the ground was not there at the end of the last one:
  // the camera is then too low.
  const lift = () => {
    const ground = map.is3d ? map.queryTerrainElevation(map.getCenter()) : null;
    if (ground !== null && Math.abs(ground - map.getCenterElevation()) > 1) map.jumpTo({ center: map.getCenter(), zoom: map.getZoom() });
  };
  map.on('moveend', lift);
  map.on('idle', lift);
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

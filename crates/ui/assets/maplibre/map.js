// The map of the Search, Directions and Analysis Tools (docs/architecture/ui.md): MapLibre GL 6.10 with the Basemap of this
// server. If that Service is off or has no style, the public OpenFreeMap basemap (OpenStreetMap data, no key). The style follows the theme of the page.
import * as maplibregl from './maplibre-gl.mjs';

// A busy server (503) has a Basemap: ask again, else the map of another server would show.
async function read(name, tries) {
  const r = await fetch(`/basemap/${name}.json`).catch(() => null);
  if (r?.status === 503 && tries) {
    await new Promise((done) => setTimeout(done, 2000));
    return read(name, tries - 1);
  }
  return r?.ok ? r.json().catch(() => ({})) : {};
}
const catalog = await read('catalog', 3);
const { bounds = [-180, -90, 180, 90] } = catalog.styles ? await read('tiles', 3) : {};
const own = catalog.styles || [];
const url = (name) => `${location.origin}/basemap/styles/${name}.json`;
// The style of the map: the one the user chose on the Map Tool, else the one of the theme and the language of the page.
const style = (map) => {
  if (map && map.chosen) return url(map.chosen);
  const theme = document.documentElement.getAttribute('data-theme') === 'dark' ? 'dark' : 'light';
  const lang = (document.documentElement.lang || navigator.language).slice(0, 2);
  const name = [`${theme}-${lang}`, `${theme}-en`, theme].find((n) => own.includes(n));
  if (map) map.current = name;
  return name ? url(name) : `https://tiles.openfreemap.org/styles/${theme === 'dark' ? 'dark' : 'positron'}`;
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

// MapLibre does not ask again for what failed: a busy server (503) then leaves the map grey. This asks again after 2 s, 4 s,
// 8 s, 16 s and 32 s. A move of the map starts the count again.
function retry(map) {
  let tries = 0;
  let timer = null;
  let whole = false;
  const failed = new Map();
  map.on('moveend', () => (tries = 0));
  map.once('remove', () => clearTimeout(timer));
  map.on('error', ({ error, tile, sourceId }) => {
    if (error?.status !== 503) return;
    if (!tile) whole = true; // the style, or the description of a source
    else failed.set(sourceId, [...(failed.get(sourceId) || []), tile.tileID.canonical]);
    if (timer || tries >= 5) return;
    timer = setTimeout(() => {
      const sources = [...failed];
      const all = whole;
      failed.clear();
      timer = null;
      whole = false;
      if (all) map.setStyle(style(map), { diff: false });
      else for (const [id, tiles] of sources) if (map.getSource(id)) map.refreshTiles(id, tiles);
    }, 2000 * 2 ** tries++);
  });
}

// The map in the page. Each one holds a WebGL context, and a browser gives only some of them.
let live = null;

// Mounts the map in the element `id`. A click on the map gives its point to `onPick(lat, lon, route)`. `route` is null if
// the click is not on an alternative route.
export function mount(id, lat, lon, onPick) {
  live?.remove();
  // A Basemap of one region, and the first point is not in it: show the region, not an empty map.
  const [west, south, east, north] = bounds;
  const view = lon < west || lon > east || lat < south || lat > north ? { bounds } : { center: [lon, lat], zoom: 15 };
  const map = new maplibregl.Map({ container: id, ...view, style: style(null), maxPitch: 80, attributionControl: { compact: true } });
  live = map;
  map.last = { features: empty, point: empty };
  // A new style deletes the layers of the Features: add them again after each style.
  let shown = style(map); // sets map.current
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
    // The areas (isochrones) are below the lines, with the colour that Valhalla gives.
    const area = ['in', ['geometry-type'], ['literal', ['Polygon', 'MultiPolygon']]];
    map.addLayer({ id: 'areas', type: 'fill', source: 'features', filter: area, paint: { 'fill-color': ['coalesce', ['get', 'fill'], '#0e7c9c'], 'fill-opacity': ['case', ['has', 'visible'], 0.45, 0.22] } });
    map.addLayer({ id: 'areas-edge', type: 'line', source: 'features', filter: area, paint: { 'line-color': ['coalesce', ['get', 'fill'], '#0e7c9c'], 'line-width': ['case', ['has', 'visible'], 0.5, 2] } });
    // The alternative routes are below the selected one.
    const other = ['to-boolean', ['get', 'other']];
    map.addLayer({ id: 'others-edge', type: 'line', source: 'features', filter: ['all', ['==', ['geometry-type'], 'LineString'], other], layout: { 'line-cap': 'round', 'line-join': 'round' }, paint: { 'line-color': '#4f7f91', 'line-width': 8 } });
    map.addLayer({ id: 'others', type: 'line', source: 'features', filter: ['all', ['==', ['geometry-type'], 'LineString'], other], layout: { 'line-cap': 'round', 'line-join': 'round' }, paint: { 'line-color': '#a9d3e0', 'line-width': 5 } });
    map.addLayer({ id: 'lines-edge', type: 'line', source: 'features', filter: ['all', ['==', ['geometry-type'], 'LineString'], ['!', other]], layout: { 'line-cap': 'round', 'line-join': 'round' }, paint: { 'line-color': '#ffffff', 'line-width': 9 } });
    map.addLayer({ id: 'lines', type: 'line', source: 'features', filter: ['all', ['==', ['geometry-type'], 'LineString'], ['!', other]], layout: { 'line-cap': 'round', 'line-join': 'round' }, paint: { 'line-color': ['coalesce', ['get', 'color'], '#0e7c9c'], 'line-width': 5 } });
    map.addLayer({ id: 'features', type: 'circle', source: 'features', filter: ['all', ['==', ['geometry-type'], 'Point'], ['!', ['has', 'number']]], paint: dot('#0e7c9c', 6) });
    // The numbered places of the Analysis Tool: the number in the dot, the depot ("0") in the red of the mark.
    const numbered = ['all', ['==', ['geometry-type'], 'Point'], ['has', 'number']];
    map.addLayer({ id: 'numbers', type: 'circle', source: 'features', filter: numbered, paint: dot(['case', ['==', ['get', 'number'], '0'], '#e5482d', '#0e7c9c'], 11) });
    map.addLayer({ id: 'numbers-text', type: 'symbol', source: 'features', filter: numbered, layout: { 'text-field': ['get', 'number'], 'text-font': ['Noto Sans Regular'], 'text-size': 12, 'text-allow-overlap': true, 'text-ignore-placement': true }, paint: { 'text-color': '#ffffff' } });
    map.addLayer({ id: 'point', type: 'circle', source: 'point', paint: dot('#e5482d', 7) });
  });
  retry(map);
  map.addControl(new maplibregl.NavigationControl({ visualizePitch: true }));
  map.addControl(new Button3d());
  map.addControl(new maplibregl.ScaleControl());
  map.on('click', ({ lngLat, point: { x, y } }) => {
    const near = map.getLayer('others') ? map.queryRenderedFeatures([[x - 5, y - 5], [x + 5, y + 5]], { layers: ['others', 'lines'] }) : [];
    const route = near[0]?.layer.id === 'others' ? near[0].properties.route : null;
    // A click on a copy of the world.
    const { lat, lng } = lngLat.wrap();
    onPick(lat, lng, route);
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
  const popup = new maplibregl.Popup({ closeButton: false, closeOnClick: false, className: 'atlas-popup' });
  map.on('mousemove', 'features', (e) => {
    map.getCanvas().style.cursor = 'pointer';
    const { label } = e.features[0].properties;
    if (label) popup.setLngLat(e.features[0].geometry.coordinates).setText(label).addTo(map);
  });
  map.on('mouseleave', 'features', () => {
    map.getCanvas().style.cursor = '';
    popup.remove();
  });
  const observer = new MutationObserver(() => {
    const next = style(map);
    if (!map.chosen && next !== shown) map.setStyle((shown = next));
  });
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme', 'lang'] });
  map.once('remove', () => observer.disconnect());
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
  // The user places numbered points with clicks: the view stays where it is, if it has the last one.
  const last = features.at(-1);
  if (last && features.every((f) => f.properties && 'number' in f.properties) && map.getBounds().contains(last.geometry.coordinates)) return;
  const outer = { LineString: (c) => c, Polygon: (c) => c[0], MultiPolygon: (c) => c.flatMap((p) => p[0]) };
  const coords = features.flatMap((f) => (outer[f.geometry.type] || ((c) => [c]))(f.geometry.coordinates));
  if (lat !== null) coords.push([lon, lat]);
  if (coords.length === 1) map.easeTo({ center: coords[0], zoom: Math.max(map.getZoom(), 15) });
  if (coords.length > 1) {
    const b = coords.reduce((b, c) => b.extend(c), new maplibregl.LngLatBounds(coords[0], coords[0]));
    map.fitBounds(b, { padding: 48, maxZoom: 18 });
  }
}

// Puts the red point at a place of the route, below the pointer of the height profile. `lat` null: no point.
export function mark(map, lat, lon) {
  map.last.point = lat === null ? empty : { type: 'Feature', geometry: { type: 'Point', coordinates: [lon, lat] }, properties: {} };
  map.getSource('point')?.setData(map.last.point);
}

// Puts the style `name` of the Basemap on the map.
export function choose(map, name) {
  map.chosen = map.current = name;
  map.setStyle(style(map));
}

// A small image of each style of the Basemap, at the center of the map: name -> data URL, and `current`, the style of
// the map.
export async function thumbnails(map, names) {
  const box = document.createElement('div');
  box.style.cssText = 'position:fixed;left:-10000px;top:0;width:320px;height:180px';
  document.body.appendChild(box);
  const small = new maplibregl.Map({
    container: box,
    center: map.getCenter(),
    zoom: Math.max(map.getZoom() - 1, 11),
    style: url(names[0]),
    interactive: false,
    attributionControl: false,
    canvasContextAttributes: { preserveDrawingBuffer: true },
  });
  const out = {};
  for (const [i, name] of names.entries()) {
    if (i) small.setStyle(url(name));
    // shortcut: 10 s at most for a style; a slow tile leaves a part of the image empty.
    await new Promise((done) => { small.once('idle', done); setTimeout(done, 10000); });
    out[name] = small.getCanvas().toDataURL('image/webp', 0.8);
  }
  small.remove();
  box.remove();
  return { images: out, current: map.current };
}

// Downloads a PNG image that the server draws (`basemap.md` D163): the part of the map on the screen, or the `lines`
// (encoded, 6 digits) with a pin at each of the `points`. Gives the text of the error, or null.
export async function image(map, lines, points) {
  const box = map.getContainer();
  const [width, height] = [box.clientWidth, box.clientHeight].map((v) => Math.min(Math.max(v, 1), 2048));
  const { lng, lat } = map.getCenter().wrap();
  // The server counts the zoom as TileServer GL: one more than MapLibre.
  const position = lines.length ? 'auto' : `${lng.toFixed(6)},${lat.toFixed(6)},${(map.getZoom() + 1).toFixed(2)}`;
  const ratio = width * height * 4 <= 8e6 ? '@2x' : '';
  const response = await fetch(`/basemap/styles/${map.current}/static/${position}/${width}x${height}${ratio}.png`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      path: lines.map((l) => `stroke:#0e7c9c|width:5|border:#ffffff|borderwidth:2|enc6:${l}`),
      marker: points.map((p) => p.join(',')),
    }),
  }).catch(() => null);
  if (!response || !response.ok) return (response && (await response.json().catch(() => ({}))).error) || 'network';
  const link = document.createElement('a');
  link.href = URL.createObjectURL(await response.blob());
  link.download = 'map.png';
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 10000);
  return null;
}

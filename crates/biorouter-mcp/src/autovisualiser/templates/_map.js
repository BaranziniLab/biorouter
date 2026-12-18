// Natural Earth 1:110m land is an orientation aid. At local scales use
// coordinates and the supplied observations, not a highly simplified coast.
//
// In a figure, offlineMap() draws the land in the figure's own picture: `fit(places)`, or `setView(center, zoom)` with the zoom
// of a web map (after a fit, only where it is the closer look), then `draw(svg, [left, top, right, bottom])`, which gives
// `at(lng, lat)`, `path(geometry)`, a clipped `layer` and the `bar` for distance.
// Figures saved before this style hold the older runtime and still get the Leaflet map below.
function offlineMap() {
    const V = window.BioRouterViz;
    if (!V?.style) return leafletMap();
    const rad = Math.PI / 180, EARTH = 6371, { sin, cos, sqrt, abs, min, max } = Math;
    const range = (list, k) => list.reduce(([lo, hi], p) => [min(lo, p[k]), max(hi, p[k])], [Infinity, -Infinity]);

    // Three maps of the globe, each true to area or close to it: Equal Earth for the world, Albers for a country or a
    // continent, plain latitude and longitude by the equator. `mid` is the meridian in the middle.
    const equalEarth = (mid) => ([lng, lat]) => {
        const t = Math.asin((sqrt(3) / 2) * sin(lat * rad)), t2 = t * t, t6 = t2 ** 3;
        return [((lng - mid) * rad * cos(t)) / ((sqrt(3) / 2) * (1.340264 - 0.243318 * t2 + t6 * (0.006251 + 0.034164 * t2))), -t * (1.340264 - 0.081106 * t2 + t6 * (0.000893 + 0.003796 * t2))];
    };
    const regional = (mid, [south, north]) => {
        const [a, b] = [south + (north - south) / 6, north - (north - south) / 6].map((v) => sin(v * rad)), n = (a + b) / 2, level = (south + north) / 2;
        if (abs(n) < 0.15) return ([lng, lat]) => [(lng - mid) * rad * cos(level * rad), -lat * rad];
        const c = 1 - a * a + 2 * n * a, far = (lat) => sqrt(max(0, c - 2 * n * sin(lat * rad))) / n, base = far(level);
        return ([lng, lat]) => { const r = far(lat), t = n * (lng - mid) * rad; return [r * sin(t), r * cos(t) - base]; };
    };

    const choose = (west, east, lats) => {
        const world = east - west > 130 || lats[1] - lats[0] > 70, mid = east - west > 200 ? 0 : (west + east) / 2;
        return { mid, world, project: world ? equalEarth(mid) : regional(mid, lats), near: (lng) => lng - 360 * Math.round((lng - mid) / 360) };
    };

    // A ring as a path: longitudes run on over the date line, long edges bend with the map, and a ring that reaches past
    // the far side of the globe is drawn on both sides.
    const trace = (ring, at, { mid, world }) => {
        let turn = 0, last = ring[0][0], lo = Infinity, hi = -Infinity, d = '';
        const points = [];
        for (const [x, y] of ring) {
            const jump = x + turn - last;
            if (abs(jump) > 180 && abs(jump) < 359.5) turn -= 360 * Math.sign(jump);
            const lng = x + turn, from = points.at(-1), steps = from ? min(200, Math.ceil(max(abs(lng - from[0]), abs(y - from[1])) / 3)) : 1;
            for (let i = 1; i < steps; i++) points.push([from[0] + ((lng - from[0]) * i) / steps, from[1] + ((y - from[1]) * i) / steps]);
            points.push([lng, y]); last = lng; lo = min(lo, lng); hi = max(hi, lng);
        }
        const home = 360 * Math.round((mid - (lo + hi) / 2) / 360);
        for (const k of [0, -360, 360]) {
            const by = home + k;
            if (k && (!world || hi + by <= mid - 180 || lo + by >= mid + 180)) continue;
            d += 'M' + points.map(([lng, lat]) => at(lng + by, lat).map((v) => Math.round(v * 10) / 10).join(' ')).join('L') + 'Z';
        }
        return d;
    };
    const rings = (g) => (g?.type === 'Polygon' ? g.coordinates : g?.type === 'MultiPolygon' ? g.coordinates.flat() : g?.type === 'GeometryCollection' ? g.geometries.flatMap(rings) : []).filter((r) => r.length > 2);

    let whole, close;
    const pick = (width) => (close && (!whole || close.scale > (1.05 * width) / (whole.box[2] - whole.box[0])) ? close : whole);
    const map = {
        rings,
        // Everything in `places` ([lng, lat] each) is in view, with some land round it.
        fit(places) {
            if (!places.length) places = [[-168, -52], [178, 74]];
            const lngs = [...new Set(places.map((p) => p[0]))].sort((a, b) => a - b), gaps = lngs.map((v, i) => (i ? v - lngs[i - 1] : v + 360 - lngs.at(-1))), cut = gaps.indexOf(gaps.reduce((a, b) => max(a, b)));
            // Over the date line only where that shows the places much closer together.
            const over = cut && 360 - gaps[cut] < (lngs.at(-1) - lngs[0]) * 0.6, view = choose(...(over ? [lngs[cut], lngs[cut - 1] + 360] : [lngs[0], lngs.at(-1)]), range(places, 1));
            const at = places.map(([lng, lat]) => view.project([view.near(lng), lat])), [x0, x1] = range(at, 0), [y0, y1] = range(at, 1), alone = x1 - x0 + y1 - y0 < 1e-5 ? 0.2 : 0;
            whole = { ...view, box: [x0 - alone, y0 - alone / 2, x1 + alone, y1 + alone / 2] };
            return map;
        },
        setView([lat, lng], zoom) {
            const half = min(180, (760 / 512) * (360 / 2 ** zoom)), tall = min(85, half * 0.6 * cos(lat * rad)), view = choose(lng - half, lng + half, [max(-85, lat - tall), min(85, lat + tall)]), [x, y] = view.project([view.near(lng), lat]);
            close = { ...view, box: [x, y, x, y], scale: (EARTH * 2 ** zoom) / (156.543 * cos(lat * rad)) };
            return map;
        },
        // The height that shows the view without empty ground.
        height(width) {
            const { scale, world, box } = pick(width);
            return Math.round(scale ? width * 0.58 : width * max(world ? 0.45 : 0.5, min(0.72, (box[3] - box[1]) / (box[2] - box[0] || 1) + 0.08)));
        },
        draw(svg, [left, top, right, bottom], pad = 4) {
            const view = pick(right - left), { mid, world, project, near, box, scale } = view, k = scale ?? min((right - left - 2 * pad) / (box[2] - box[0] || 1e-9), (bottom - top - 2 * pad) / (box[3] - box[1] || 1e-9));
            const [cx, cy] = [(box[0] + box[2]) / 2, (box[1] + box[3]) / 2], [mx, my] = [(left + right) / 2, (top + bottom) / 2], on = (lng, lat) => { const [x, y] = project([lng, lat]); return [mx + (x - cx) * k, my + (y - cy) * k]; };
            const id = 'fig-map' + document.querySelectorAll('clipPath').length, clip = (name, d) => V.el(V.el(svg, 'clipPath', { id: id + name }), 'path', { d });
            clip('a', `M${left} ${top}H${right}V${bottom}H${left}Z`);
            let layer = V.el(svg, 'g', { 'clip-path': `url(#${id}a)` });
            if (world) {
                const edge = []; for (let lat = -90; lat <= 90; lat += 3) { edge.unshift(on(mid - 180, lat)); edge.push(on(mid + 180, lat)); }
                clip('b', 'M' + edge.map((p) => p.join(' ')).join('L') + 'Z');
                layer = V.el(layer, 'g', { 'clip-path': `url(#${id}b)` });
            }
            const path = (geometry) => rings(geometry).map((r) => trace(r, on, view)).join(''), kilometers = ((right - left) / k) * EARTH;
            if (kilometers > 450) V.el(layer, 'path', { d: offlineLand.features.map((f) => path(f.geometry)).join(''), fill: V.style.fill });
            // A bar for distance, where the map is small enough for one to be true all over it. It takes the free corner at the
            // bottom, left before right, and is left out where both are taken.
            const bar = (size, marks) => {
                const one = 10 ** Math.floor(Math.log10(kilometers / 4)), long = [5, 2, 1].find((s) => s * one <= kilometers / 4) * one, w = (long / EARTH) * k, text = long < 1 ? `${V.format(long * 1000)} m` : `${V.format(long, long < 10 ? 0 : 1)} km`, wide = max(w, V.measure(text, size)) + 8, high = size * 1.9;
                const taken = (m, x0) => (m.inside ? [0, 0.5, 1].some((t) => m.inside(x0 + t * wide, bottom - 4) || m.inside(x0 + t * wide, bottom - high)) : m.x + m.r > x0 - 4 && m.x - m.r < x0 + wide && m.y + m.r > bottom - high - 4);
                const x0 = [left, right - wide].find((x) => !marks.some((m) => taken(m, x)));
                if (world || x0 == null) return;
                V.write(svg, text, { x: x0 + 2, y: bottom - 10, 'font-size': size, fill: V.style.muted });
                V.el(svg, 'line', { x1: x0 + 2, y1: bottom - 3, x2: x0 + 2 + w, y2: bottom - 3, stroke: V.style.muted, 'stroke-width': 1.25 });
            };
            return { at: (lng, lat) => on(near(lng), lat), path, layer, bar };
        },
    };
    return map;
}

function leafletMap() {
    const map = L.map('map', {
        attributionControl: false, minZoom: 1, maxZoom: 18,
        maxBounds: [[-85.05113, -180], [85.05113, 180]]
    });
    const container = map.getContainer();
    container.style.backgroundColor = BioRouterViz.dark ? '#1f2a31' : '#eaf2f6';
    L.control.scale({ imperial: false }).addTo(map);
    L.control.attribution({ prefix: false, position: 'bottomleft' })
        .addAttribution('Natural Earth · 1:110m').addTo(map);

    const pane = map.createPane('coast');
    pane.style.zIndex = '220';
    pane.style.pointerEvents = 'none';
    const land = L.geoJSON(offlineLand, {
        pane: 'coast', interactive: false,
        style: {
            color: BioRouterViz.colors.muted, opacity: 0.65, weight: 1,
            fillColor: BioRouterViz.dark ? '#41433c' : '#faf8ee', fillOpacity: 1
        }
    }).addTo(map);

    const grid = document.createElement('canvas');
    grid.setAttribute('aria-hidden', 'true');
    grid.style.cssText = 'position:absolute;inset:0;pointer-events:none;z-index:250';
    container.append(grid);
    function redraw() {
        const size = map.getSize();
        const ratio = Math.min(window.devicePixelRatio || 1, 2);
        grid.style.width = size.x + 'px';
        grid.style.height = size.y + 'px';
        grid.width = Math.ceil(size.x * ratio);
        grid.height = Math.ceil(size.y * ratio);
        grid.hidden = false;
        const ctx = grid.getContext('2d');
        ctx.scale(ratio, ratio);
        ctx.font = '12px system-ui, sans-serif';
        ctx.fillStyle = ctx.strokeStyle = BioRouterViz.colors.text;
        const bounds = map.getBounds();
        function axis(min, max, pixels, longitude) {
            const spacing = (max - min) / Math.max(1, pixels / 120);
            if (!Number.isFinite(spacing) || spacing <= 0) return;
            const base = 10 ** Math.floor(Math.log10(spacing));
            const step = [1, 2, 5, 10].find(unit => unit * base >= spacing) * base;
            const digits = Math.max(0, Math.min(6, -Math.floor(Math.log10(step))));
            const first = Math.ceil(min / step);
            const last = Math.floor(max / step);
            for (let i = first; i <= last; i++) {
                const value = i * step;
                const point = map.latLngToContainerPoint(longitude ? [0, value] : [value, 0]);
                const label = Math.abs(value).toFixed(digits) + '°' +
                    (value === 0 ? '' : longitude ? (value < 0 ? 'W' : 'E') : (value < 0 ? 'S' : 'N'));
                ctx.beginPath();
                ctx.moveTo(longitude ? point.x : 0, longitude ? 0 : point.y);
                ctx.lineTo(longitude ? point.x : size.x, longitude ? size.y : point.y);
                ctx.globalAlpha = 0.13;
                ctx.stroke();
                ctx.globalAlpha = 0.75;
                if (longitude && point.x > 45 && point.x < size.x - 80) ctx.fillText(label, point.x + 4, 18);
                if (!longitude && point.y > 88 && point.y < size.y - 45) ctx.fillText(label, 6, point.y - 5);
            }
        }
        axis(Math.max(-180, bounds.getWest()), Math.min(180, bounds.getEast()), size.x, true);
        axis(Math.max(-85, bounds.getSouth()), Math.min(85, bounds.getNorth()), size.y, false);
        const detail = map.getZoom() > 7;
        if (detail && map.hasLayer(land)) map.removeLayer(land);
        if (!detail && !map.hasLayer(land)) map.addLayer(land);
    }
    map.on('movestart', () => { grid.hidden = true; });
    map.on('moveend resize', redraw);
    return map;
}

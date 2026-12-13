// Natural Earth 1:110m land is an orientation aid. At local scales use
// coordinates and the supplied observations, not a highly simplified coast.
function offlineMap() {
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

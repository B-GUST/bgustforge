pub const DASHBOARD_HTML: &str = r#"<!DOCTYPE html>
<html lang="es">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>bgustforge · Ecosystem Dashboard</title>
<style>
  :root {
    --bg: #0e1116;
    --fg: #e6edf3;
    --muted: #7d8590;
    --accent: #58a6ff;
    --good: #3fb950;
    --bad: #f85149;
    --card: #161b22;
    --border: #30363d;
  }
  * { box-sizing: border-box; }
  body {
    margin: 0;
    background: var(--bg);
    color: var(--fg);
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    padding: 24px;
  }
  h1 { margin: 0 0 8px; font-size: 28px; font-weight: 600; }
  p.lead { color: var(--muted); margin: 0 0 24px; }
  .row { display: grid; grid-template-columns: repeat(auto-fit, minmax(320px, 1fr)); gap: 16px; }
  .card {
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 16px;
  }
  .card h3 { margin: 0 0 8px; font-size: 16px; }
  .card code { background: #0d1117; padding: 2px 6px; border-radius: 4px; font-size: 12px; }
  .tag {
    display: inline-block;
    background: #21262d;
    color: var(--muted);
    padding: 2px 8px;
    border-radius: 12px;
    font-size: 11px;
    margin-right: 4px;
  }
  .badge { padding: 2px 8px; border-radius: 12px; font-size: 11px; font-weight: 600; }
  .badge.ok { background: rgba(63, 185, 80, 0.15); color: var(--good); }
  .badge.fail { background: rgba(248, 81, 73, 0.15); color: var(--bad); }
  table { width: 100%; border-collapse: collapse; }
  th, td { text-align: left; padding: 8px; border-bottom: 1px solid var(--border); }
  th { color: var(--muted); font-weight: 500; font-size: 12px; text-transform: uppercase; }
  button {
    background: var(--accent);
    color: #fff;
    border: 0;
    border-radius: 6px;
    padding: 8px 12px;
    cursor: pointer;
    font-weight: 500;
  }
  button:hover { opacity: 0.85; }
  pre { background: #0d1117; padding: 12px; border-radius: 6px; overflow-x: auto; font-size: 12px; }
</style>
</head>
<body>
  <h1>🌐 bgustforge · Ecosystem Dashboard</h1>
  <p class="lead">Phase 5 UI — local-only, auto-discovered connectors (bgustserver :3000).</p>

  <div class="row">
    <div class="card">
      <h3>📡 Connectors</h3>
      <table id="connectors-table">
        <thead><tr><th>Service</th><th>URL</th><th>Tags</th><th>Health</th></tr></thead>
        <tbody><tr><td colspan="4">Loading...</td></tr></tbody>
      </table>
      <p style="margin-top:12px;">
        <button onclick="loadAll()">🔄 Refresh</button>
        <button onclick="loadHealth()">❤️‍🩹 Run health checks</button>
      </p>
    </div>

    <div class="card">
      <h3>🧠 Forge recipes</h3>
      <p>Available backbones, adapters, and hybrid orders.</p>
      <pre id="recipes-payload">Loading...</pre>
      <button onclick="loadRecipes()">Load recipes</button>
    </div>
  </div>

  <div class="card" style="margin-top:16px;">
    <h3>🩺 Health report</h3>
    <table id="health-table">
      <thead><tr><th>Service</th><th>Status</th><th>HTTP</th><th>Latency</th><th>Error</th></tr></thead>
      <tbody><tr><td colspan="5">No checks yet.</td></tr></tbody>
    </table>
  </div>

<script>
const CONNECTORS_URL = '/api/v1/connectors';
const HEALTH_URL = '/api/v1/connectors/health';
const RECIPES_URL = '/v1/forge/recipes';

async function fetchJson(url) {
  try {
    const r = await fetch(url, { headers: { 'Accept': 'application/json' } });
    if (!r.ok) return { error: 'HTTP ' + r.status };
    return await r.json();
  } catch (e) {
    return { error: String(e) };
  }
}

async function loadConnectors() {
  const data = await fetchJson(CONNECTORS_URL);
  const tbody = document.querySelector('#connectors-table tbody');
  if (data.error || !data.connectors) {
    tbody.innerHTML = `<tr><td colspan="4">⚠️ ${data.error || 'no data'} (catalog fetched from <code>${CONNECTORS_URL}</code> on bgustserver :3000)</td></tr>`;
    return;
  }
  tbody.innerHTML = data.connectors.map(c => `
    <tr>
      <td><strong>${c.name}</strong></td>
      <td><code>${c.base_url}</code></td>
      <td>${(c.tags || []).map(t => `<span class="tag">${t}</span>`).join('')}</td>
      <td><span class="badge ok">enabled</span></td>
    </tr>
  `).join('');
}

async function loadHealth() {
  const data = await fetchJson(HEALTH_URL);
  const tbody = document.querySelector('#health-table tbody');
  if (data.error || !Array.isArray(data)) {
    tbody.innerHTML = `<tr><td colspan="5">⚠️ ${data.error || 'no data'} (bgustserver :3000 not reachable)</td></tr>`;
    return;
  }
  tbody.innerHTML = data.map(h => `
    <tr>
      <td>${h.name}</td>
      <td>${h.healthy ? '<span class="badge ok">healthy</span>' : '<span class="badge fail">down</span>'}</td>
      <td>${h.status_code ?? '—'}</td>
      <td>${h.latency_ms != null ? h.latency_ms + ' ms' : '—'}</td>
      <td>${h.error ? '<code>' + h.error + '</code>' : ''}</td>
    </tr>
  `).join('');
}

async function loadRecipes() {
  const data = await fetchJson(RECIPES_URL);
  document.getElementById('recipes-payload').textContent = JSON.stringify(data, null, 2);
}

async function loadAll() {
  await Promise.all([loadConnectors(), loadHealth(), loadRecipes()]);
}

loadAll();
setInterval(loadHealth, 15000);
</script>
</body>
</html>
"#;

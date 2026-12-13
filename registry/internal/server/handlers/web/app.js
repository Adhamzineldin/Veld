// ── State ──────────────────────────────────────────────────────────────────────
const S = {
  user: null,
  pkgs: [],
  orgs: [],
  currentPage: 'dashboard',
  pkgDetail: null,
  orgDetail: null,
  partialJWT: null,
  deprecateTarget: null,
};

// ── API ────────────────────────────────────────────────────────────────────────
async function api(method, path, body) {
  const opts = { method, headers: {} };
  if (body) { opts.headers['Content-Type'] = 'application/json'; opts.body = JSON.stringify(body); }
  const r = await fetch('/api/v1' + path, opts);
  const txt = await r.text();
  let data;
  try { data = JSON.parse(txt); } catch { data = { error: txt }; }
  if (!r.ok) throw new Error(data?.error || `HTTP ${r.status}`);
  return data;
}

// ── Auth ───────────────────────────────────────────────────────────────────────
function switchAuthTab(t) {
  document.getElementById('tab-login').classList.toggle('active', t === 'login');
  document.getElementById('tab-register').classList.toggle('active', t === 'register');
  document.getElementById('login-form').classList.toggle('hidden', t !== 'login');
  document.getElementById('register-form').classList.toggle('hidden', t !== 'register');
  document.getElementById('totp-step').classList.add('hidden');
}

function showLoginForm() {
  document.getElementById('login-form').classList.remove('hidden');
  document.getElementById('totp-step').classList.add('hidden');
}

async function doLogin() {
  const email = document.getElementById('login-email').value.trim();
  const password = document.getElementById('login-password').value;
  try {
    const r = await api('POST', '/auth/login', { email, password });
    if (r.totp_required) {
      S.partialJWT = r.partial;
      document.getElementById('login-form').classList.add('hidden');
      document.getElementById('totp-step').classList.remove('hidden');
      document.getElementById('totp-code').focus();
    } else {
      S.user = r.user;
      enterApp();
    }
  } catch (e) { toast(e.message, 'error'); }
}

async function doTOTPLogin() {
  const code = document.getElementById('totp-code').value.replace(/\s/g, '');
  try {
    const r = await api('POST', '/auth/totp-login', { partial: S.partialJWT, code });
    S.user = r.user;
    enterApp();
  } catch (e) { toast(e.message, 'error'); }
}

async function doRegister() {
  const username = document.getElementById('reg-username').value.trim();
  const email = document.getElementById('reg-email').value.trim();
  const password = document.getElementById('reg-password').value;
  try {
    const r = await api('POST', '/auth/register', { username, email, password });
    S.user = r.user;
    enterApp();
  } catch (e) { toast(e.message, 'error'); }
}

async function doLogout() {
  try { await api('POST', '/auth/logout'); } catch {}
  S.user = null;
  document.getElementById('app').classList.add('hidden');
  document.getElementById('auth-screen').classList.add('show');
  document.getElementById('login-form').classList.remove('hidden');
  document.getElementById('totp-step').classList.add('hidden');
  document.getElementById('register-form').classList.add('hidden');
}

async function resendVerification() {
  try {
    await api('POST', '/auth/resend-verification');
    toast('Verification email sent! Check your inbox.', 'success');
  } catch (e) { toast(e.message, 'error'); }
}

// ── Email verify from URL ──────────────────────────────────────────────────────
async function checkEmailVerifyToken() {
  const hash = window.location.hash;
  const m = hash.match(/\/verify-email\?token=([^&]+)/);
  if (!m) return;
  try {
    await api('POST', '/auth/verify-email', { token: m[1] });
    toast('Email verified successfully! Welcome to Veld Registry.', 'success');
    window.location.hash = '#/';
    if (S.user) { S.user.email_verified = true; updateVerifyBanner(); }
  } catch (e) { toast('Verification failed: ' + e.message, 'error'); }
}

// ── App init ───────────────────────────────────────────────────────────────────
async function init() {
  await checkEmailVerifyToken();
  try {
    S.user = await api('GET', '/auth/me');
    enterApp();
  } catch {
    document.getElementById('auth-screen').classList.add('show');
  }
}

function enterApp() {
  document.getElementById('auth-screen').classList.remove('show');
  document.getElementById('app').classList.remove('hidden');
  updateSidebar();
  updateVerifyBanner();
  loadStats();
  loadGettingStarted();
  navigate('dashboard');
}

function updateSidebar() {
  if (!S.user) return;
  const initial = S.user.username[0].toUpperCase();
  document.getElementById('sidebar-avatar').textContent = initial;
  document.getElementById('sidebar-username').textContent = S.user.username;
  document.getElementById('sidebar-email').textContent = S.user.email;
  document.getElementById('settings-avatar').textContent = initial;
  document.getElementById('settings-username').textContent = S.user.username;
  document.getElementById('settings-email').textContent = S.user.email;
  const vEl = document.getElementById('settings-verified-status');
  vEl.textContent = S.user.email_verified ? '✓ Email verified' : '⚠ Email not verified';
  vEl.style.color = S.user.email_verified ? 'var(--success)' : 'var(--warn)';
  updateTOTPUI();
}

function updateVerifyBanner() {
  const el = document.getElementById('verify-banner');
  if (S.user && !S.user.email_verified) el.classList.remove('hidden');
  else el.classList.add('hidden');
}

// ── Navigation ─────────────────────────────────────────────────────────────────
function navigate(page) {
  S.currentPage = page;
  document.querySelectorAll('.page').forEach(p => p.classList.add('hidden'));
  document.querySelectorAll('.nav-item').forEach(n => n.classList.remove('active'));
  const el = document.getElementById('page-' + page);
  if (el) el.classList.remove('hidden');
  const btn = document.querySelector(`.nav-item[data-page="${page}"]`);
  if (btn) btn.classList.add('active');

  if (page === 'packages') loadPackages();
  else if (page === 'orgs') loadOrgs();
  else if (page === 'tokens') loadTokens();
  else if (page === 'settings') refreshSettingsUser();
}

function onSidebarSearch(q) {
  if (q.trim().length > 0) {
    navigate('packages');
    document.getElementById('pkg-search').value = q;
    filterPackages(q);
  }
}

// ── Stats ──────────────────────────────────────────────────────────────────────
async function loadStats() {
  try {
    const s = await api('GET', '/stats');
    document.getElementById('stat-users').textContent = s.users ?? 0;
    document.getElementById('stat-orgs').textContent = s.orgs ?? 0;
    document.getElementById('stat-packages').textContent = s.packages ?? 0;
    document.getElementById('stat-versions').textContent = s.versions ?? 0;
  } catch {}
}

function loadGettingStarted() {
  const reg = window.location.origin;
  document.getElementById('gs-push-block').textContent =
`# veld.config.json
{
  "registry": {
    "enabled": true,
    "url": "${reg}",
    "org": "your-org",
    "package": "your-package",
    "version": "1.0.0"
  }
}

# Push
veld push`;
  document.getElementById('gs-login-block').textContent =
`# 1. Create a token at: ${reg}/#/tokens
# 2. Authenticate the CLI
veld login --registry ${reg} --token vtk_...`;
  document.getElementById('token-login-hint').textContent =
`veld login --registry ${reg} --token vtk_...`;
}

// ── Packages ───────────────────────────────────────────────────────────────────
let allPkgs = [];

async function loadPackages() {
  const el = document.getElementById('pkg-list');
  el.innerHTML = '<div class="empty"><div class="spinner" style="margin:0 auto"></div></div>';
  try {
    const vis = document.getElementById('pkg-vis-filter').value;
    allPkgs = await api('GET', '/packages' + (vis ? '?visibility=' + vis : ''));
    renderPackages(allPkgs);
  } catch (e) { el.innerHTML = `<div class="alert alert-danger">${esc(e.message)}</div>`; }
}

function filterPackages(q) {
  const vis = document.getElementById('pkg-vis-filter').value;
  let list = allPkgs;
  if (vis) list = list.filter(p => p.visibility === vis);
  if (q.trim()) {
    const lq = q.toLowerCase();
    list = list.filter(p =>
      p.name.toLowerCase().includes(lq) ||
      (p.org_name||'').toLowerCase().includes(lq) ||
      (p.description||'').toLowerCase().includes(lq)
    );
  }
  renderPackages(list);
}

function renderPackages(pkgs) {
  const el = document.getElementById('pkg-list');
  if (!pkgs || !pkgs.length) {
    el.innerHTML = `<div class="empty"><div class="empty-icon">📦</div><div class="empty-title">No packages found</div><div class="empty-sub">Packages pushed via <span class="inline-code">veld push</span> will appear here.</div></div>`;
    return;
  }
  el.innerHTML = pkgs.map(p => `
    <div class="pkg-card" ${act('click', 'openPackage', p.org_name, p.name)}>
      <div class="pkg-card-header">
        <div class="pkg-name"><span class="pkg-scope">@${esc(p.org_name)}/</span>${esc(p.name)}</div>
        <span class="badge ${p.visibility === 'private' ? 'badge-priv' : 'badge-pub'}">${esc(p.visibility)}</span>
      </div>
      <div class="pkg-desc">${esc(p.description||'No description provided.')}</div>
      <div class="pkg-footer">
        ${p.latest_version ? `<span class="pkg-version">v${esc(p.latest_version)}</span>` : ''}
        <span>${esc(p.version_count||0)} version${p.version_count!==1?'s':''}</span>
        <span>${timeAgo(p.created_at)}</span>
      </div>
    </div>`).join('');
}

async function openPackage(org, name) {
  navigate('pkg-detail');
  document.getElementById('detail-org-name').textContent = '@' + org;
  document.getElementById('detail-pkg-name').textContent = name;
  document.getElementById('detail-full-name').textContent = `@${org}/${name}`;
  document.getElementById('detail-desc').textContent = 'Loading…';
  document.getElementById('version-list').innerHTML = '<div class="spinner" style="margin:16px auto"></div>';
  document.getElementById('detail-info-card').innerHTML = '';
  document.getElementById('detail-actions').innerHTML = '';

  try {
    const [pkg, versions] = await Promise.all([
      api('GET', `/packages/${enc(org)}/${enc(name)}`),
      api('GET', `/packages/${enc(org)}/${enc(name)}/versions`),
    ]);
    S.pkgDetail = { pkg, org, name };
    document.getElementById('detail-desc').textContent = pkg.description || '';

    // Actions
    document.getElementById('detail-actions').innerHTML = `
      <button class="btn btn-ghost btn-sm" ${act('click', 'navigate', 'packages')}>← Back</button>`;

    // Info card
    const latest = versions && versions[0];
    document.getElementById('detail-info-card').innerHTML = `
      <div class="section-title mb-3">Package info</div>
      <table style="width:100%;border:none">
        <tr><td class="text-muted text-sm" style="padding:5px 0;border:none">Scope</td><td style="padding:5px 0;border:none;font-family:var(--mono);font-size:12px">@${esc(org)}</td></tr>
        <tr><td class="text-muted text-sm" style="padding:5px 0;border:none">Visibility</td><td style="padding:5px 0;border:none"><span class="badge ${pkg.visibility==='private'?'badge-priv':'badge-pub'}">${esc(pkg.visibility)}</span></td></tr>
        <tr><td class="text-muted text-sm" style="padding:5px 0;border:none">Latest</td><td style="padding:5px 0;border:none;font-family:var(--mono);font-size:12px">${latest ? 'v'+esc(latest.version) : '—'}</td></tr>
        <tr><td class="text-muted text-sm" style="padding:5px 0;border:none">Versions</td><td style="padding:5px 0;border:none">${versions ? versions.length : 0}</td></tr>
        <tr><td class="text-muted text-sm" style="padding:5px 0;border:none">Published</td><td style="padding:5px 0;border:none">${timeAgo(pkg.created_at)}</td></tr>
      </table>`;

    // Versions
    if (!versions || !versions.length) {
      document.getElementById('version-list').innerHTML = '<div class="empty"><div class="empty-icon">📦</div><div class="empty-title">No versions yet</div></div>';
    } else {
      document.getElementById('version-list').innerHTML = versions.map(v => `
        <div class="version-row">
          <span class="version-tag">v${esc(v.version)}</span>
          <div class="version-meta">
            ${v.deprecated ? `<span class="badge badge-dep">deprecated</span> ${esc(v.deprecated)} · ` : ''}
            ${formatBytes(v.tarball_size)} · ${timeAgo(v.published_at)}
          </div>
          <div class="version-actions">
            <button class="btn btn-ghost btn-xs" ${act('click', 'copyText2', 'veld pull @' + org + '/' + name + '@' + v.version)}>Copy pull</button>
            ${!v.deprecated ? `<button class="btn btn-ghost btn-xs" ${act('click', 'openDeprecate', org, name, v.version)}>Deprecate</button>` : ''}
          </div>
        </div>`).join('');
    }

    // Install tab
    const latest_version = latest ? latest.version : '1.0.0';
    document.getElementById('install-dep-code').textContent =
      `"dependencies": {\n  "@${org}/${name}": "${latest_version}"\n}`;
    document.getElementById('install-pull-code').textContent =
      `veld pull @${org}/${name}@${latest_version}`;
    document.getElementById('install-import-code').textContent =
      `import @${org}/${name}\n// or specific files:\nimport @${org}/${name}/models/*`;
  } catch (e) { toast(e.message, 'error'); }
}

function detailTab(tab, btn) {
  document.querySelectorAll('#page-pkg-detail .tab').forEach(t => t.classList.remove('active'));
  btn.classList.add('active');
  document.getElementById('detail-tab-versions').classList.toggle('hidden', tab !== 'versions');
  document.getElementById('detail-tab-install').classList.toggle('hidden', tab !== 'install');
}

function openDeprecate(org, name, version) {
  S.deprecateTarget = { org, name, version };
  openModal('modal-deprecate');
}

async function doDeprecate() {
  const { org, name, version } = S.deprecateTarget;
  const reason = document.getElementById('deprecate-reason').value.trim();
  try {
    await api('POST', `/packages/${enc(org)}/${enc(name)}/${enc(version)}/deprecate`, { message: reason });
    closeModal('modal-deprecate');
    toast(`v${version} deprecated`, 'success');
    openPackage(org, name);
  } catch (e) { toast(e.message, 'error'); }
}

// ── Orgs ───────────────────────────────────────────────────────────────────────
async function loadOrgs() {
  const el = document.getElementById('orgs-list');
  el.innerHTML = '<div class="spinner" style="margin:32px auto"></div>';
  try {
    S.orgs = await api('GET', '/orgs');
    renderOrgs(S.orgs);
  } catch (e) { el.innerHTML = `<div class="alert alert-danger">${esc(e.message)}</div>`; }
}

function renderOrgs(orgs) {
  const el = document.getElementById('orgs-list');
  if (!orgs || !orgs.length) {
    el.innerHTML = `<div class="empty"><div class="empty-icon">🏛</div><div class="empty-title">No organisations yet</div><div class="empty-sub">Create one to start publishing packages under a scope like <span class="inline-code">@myorg/package</span></div><button class="btn btn-primary" data-click='["openModal","modal-create-org"]'>Create organisation</button></div>`;
    return;
  }
  el.innerHTML = `<div class="grid-2">${orgs.map(o => `
    <div class="card card-hover" ${act('click', 'openOrgDetail', o.id, o.name, o.description || '')}>
      <div style="display:flex;align-items:center;gap:12px;margin-bottom:10px">
        <div style="width:42px;height:42px;border-radius:10px;background:var(--primary-glow);border:1px solid rgba(124,58,237,.3);display:flex;align-items:center;justify-content:center;font-size:20px">🏛</div>
        <div>
          <div style="font-size:15px;font-weight:700">@${esc(o.name)}</div>
          ${o.display_name ? `<div class="text-muted text-sm">${esc(o.display_name)}</div>` : ''}
        </div>
      </div>
      ${o.description ? `<p class="text-muted text-sm">${esc(o.description)}</p>` : ''}
      <div class="text-xs text-muted mt-3">Created ${timeAgo(o.created_at)}</div>
    </div>`).join('')}</div>`;
}

async function createOrg() {
  const name = document.getElementById('new-org-name').value.trim();
  const display = document.getElementById('new-org-display').value.trim();
  const desc = document.getElementById('new-org-desc').value.trim();
  if (!name) return toast('Org name is required', 'error');
  try {
    await api('POST', '/orgs', { name, display_name: display, description: desc });
    closeModal('modal-create-org');
    toast(`Organisation @${name} created!`, 'success');
    loadOrgs();
    document.getElementById('new-org-name').value = '';
    document.getElementById('new-org-display').value = '';
    document.getElementById('new-org-desc').value = '';
  } catch (e) { toast(e.message, 'error'); }
}

async function openOrgDetail(id, name, desc) {
  S.orgDetail = { id, name };
  document.getElementById('org-detail-title').textContent = '@' + name;
  document.getElementById('org-detail-desc').textContent = desc;
  document.getElementById('org-members-list').innerHTML = '<div class="spinner" style="margin:20px auto"></div>';
  openModal('modal-org-detail');
  orgTab('members', document.querySelector('#modal-org-detail .tab'));
  try {
    const members = await api('GET', `/orgs/${enc(name)}/members`);
    renderOrgMembers(members, name);
  } catch (e) { toast(e.message, 'error'); }
}

function renderOrgMembers(members, orgName) {
  const el = document.getElementById('org-members-list');
  if (!members || !members.length) {
    el.innerHTML = '<div class="empty" style="padding:24px"><div class="empty-sub">No members yet</div></div>';
    return;
  }
  el.innerHTML = members.map(m => `
    <div class="member-row">
      <div class="member-avatar">${esc((m.username||'?')[0].toUpperCase())}</div>
      <div class="member-info">
        <div class="member-name">${esc(m.username)}</div>
        <div class="member-email">${esc(m.email||'')}</div>
      </div>
      <span class="badge badge-${m.role==='owner'?'owner':m.role==='admin'?'admin':'member'}">${esc(m.role)}</span>
      <button class="btn btn-icon btn-xs" ${act('click', 'removeMember', m.username)}>✕</button>
    </div>`).join('');
}

function orgTab(tab, btn) {
  document.querySelectorAll('#modal-org-detail .tab').forEach(t => t.classList.remove('active'));
  if (btn) btn.classList.add('active');
  document.getElementById('org-tab-members').classList.toggle('hidden', tab !== 'members');
  document.getElementById('org-tab-packages').classList.toggle('hidden', tab !== 'packages');
  if (tab === 'packages' && S.orgDetail) loadOrgPackages();
}

async function loadOrgPackages() {
  const el = document.getElementById('org-packages-list');
  el.innerHTML = '<div class="spinner" style="margin:20px auto"></div>';
  try {
    const pkgs = await api('GET', `/packages?org=${enc(S.orgDetail.name)}`);
    if (!pkgs || !pkgs.length) {
      el.innerHTML = '<div class="empty" style="padding:24px"><div class="empty-sub">No packages in this org yet</div></div>';
    } else {
      el.innerHTML = pkgs.map(p => `
        <div class="version-row">
          <span style="font-weight:600">@${esc(p.org_name)}/${esc(p.name)}</span>
          ${p.latest_version ? `<span class="pkg-version">v${esc(p.latest_version)}</span>` : ''}
          <span class="text-muted text-xs">${esc(p.version_count)} versions</span>
        </div>`).join('');
    }
  } catch {}
}

async function addMember() {
  const username = document.getElementById('add-member-username').value.trim();
  const role = document.getElementById('add-member-role').value;
  if (!username || !S.orgDetail) return;
  try {
    await api('POST', `/orgs/${enc(S.orgDetail.name)}/members`, { username, role });
    toast(`${username} added as ${role}`, 'success');
    document.getElementById('add-member-username').value = '';
    const members = await api('GET', `/orgs/${enc(S.orgDetail.name)}/members`);
    renderOrgMembers(members, S.orgDetail.name);
  } catch (e) { toast(e.message, 'error'); }
}

async function removeMember(username) {
  if (!S.orgDetail || !confirm(`Remove ${username} from @${S.orgDetail.name}?`)) return;
  try {
    await api('DELETE', `/orgs/${enc(S.orgDetail.name)}/members/${enc(username)}`);
    toast(`${username} removed`, 'success');
    const members = await api('GET', `/orgs/${enc(S.orgDetail.name)}/members`);
    renderOrgMembers(members, S.orgDetail.name);
  } catch (e) { toast(e.message, 'error'); }
}

// ── Tokens ─────────────────────────────────────────────────────────────────────
async function loadTokens() {
  const el = document.getElementById('tokens-list');
  el.innerHTML = '<div class="spinner" style="margin:32px auto"></div>';
  try {
    const tokens = await api('GET', '/tokens');
    renderTokens(tokens);
  } catch (e) { el.innerHTML = `<div class="alert alert-danger">${esc(e.message)}</div>`; }
}

function renderTokens(tokens) {
  const el = document.getElementById('tokens-list');
  if (!tokens || !tokens.length) {
    el.innerHTML = `<div class="empty"><div class="empty-icon">🔑</div><div class="empty-title">No API tokens yet</div><div class="empty-sub">Create a token to authenticate the CLI or CI/CD pipelines.</div><button class="btn btn-primary" data-click='["openModal","modal-create-token"]'>Create token</button></div>`;
    return;
  }
  el.innerHTML = tokens.map(t => {
    const scopes = (t.scopes||[]).map(s => `<span class="badge badge-scope">${esc(s)}</span>`).join(' ');
    const exp = t.expires_at ? `Expires ${timeAgo(t.expires_at)}` : 'Never expires';
    const last = t.last_used ? `Last used ${timeAgo(t.last_used)}` : 'Never used';
    return `<div class="token-item">
      <div class="token-header">
        <div class="token-name">${esc(t.name)}</div>
        <div class="flex gap-2 items-center">${scopes}</div>
        <button class="btn btn-danger btn-xs" style="margin-left:auto" ${act('click', 'deleteToken', t.id, t.name)}>Revoke</button>
      </div>
      <div class="token-footer">
        <span>${exp}</span>
        <span>·</span>
        <span>${last}</span>
        <span>·</span>
        <span class="font-mono">Created ${timeAgo(t.created_at)}</span>
      </div>
    </div>`;
  }).join('');
}

async function createToken() {
  const name = document.getElementById('new-token-name').value.trim();
  if (!name) return toast('Token name is required', 'error');
  const scopes = [];
  if (document.getElementById('scope-read').checked) scopes.push('read');
  if (document.getElementById('scope-publish').checked) scopes.push('publish');
  if (document.getElementById('scope-admin').checked) scopes.push('admin');
  if (!scopes.length) return toast('Select at least one scope', 'error');
  const expDays = parseInt(document.getElementById('new-token-exp').value) || 0;
  try {
    const tok = await api('POST', '/tokens', { name, scopes, expires_days: expDays });
    document.getElementById('new-token-value').value = tok.token;
    const reg = window.location.origin;
    document.getElementById('new-token-cli-hint').textContent =
      `veld login --registry ${reg} --token ${tok.token}`;
    document.getElementById('new-token-result').classList.remove('hidden');
    document.getElementById('new-token-btn-row').classList.add('hidden');
    loadTokens();
  } catch (e) { toast(e.message, 'error'); }
}

async function deleteToken(id, name) {
  if (!confirm(`Revoke token "${name}"? This cannot be undone.`)) return;
  try {
    await api('DELETE', '/tokens/' + enc(id));
    toast('Token revoked', 'success');
    loadTokens();
  } catch (e) { toast(e.message, 'error'); }
}

// ── TOTP Setup ─────────────────────────────────────────────────────────────────
function updateTOTPUI() {
  const enabled = S.user && S.user.totp_enabled;
  const badge = document.getElementById('totp-status-badge');
  badge.innerHTML = enabled
    ? '<span class="badge badge-pub">✓ Enabled</span>'
    : '<span class="badge badge-member">Disabled</span>';
  document.getElementById('totp-disabled-ui').classList.toggle('hidden', !!enabled);
  document.getElementById('totp-enabled-ui').classList.toggle('hidden', !enabled);
  document.getElementById('totp-setup-ui').classList.add('hidden');
}

async function startTOTPSetup() {
  document.getElementById('totp-disabled-ui').classList.add('hidden');
  document.getElementById('totp-setup-ui').classList.remove('hidden');
  const qrEl = document.getElementById('qr-container');
  qrEl.innerHTML = '<div class="spinner" style="margin:0 auto"></div>';
  try {
    const r = await api('POST', '/auth/setup-totp');
    document.getElementById('totp-secret-display').value = r.secret;
    qrEl.innerHTML = '';
    const canvas = document.createElement('canvas');
    qrEl.appendChild(canvas);
    if (typeof QRCode !== 'undefined') {
      QRCode.toCanvas(canvas, r.uri, { width: 220, margin: 3, color: { dark: '#000000', light: '#ffffff' } });
    } else {
      qrEl.innerHTML = `<div class="text-muted text-sm" style="text-align:center;padding:10px">QR library unavailable.<br/>Enter the secret manually.</div>`;
    }
  } catch (e) {
    toast(e.message, 'error');
    cancelTOTPSetup();
  }
}

function cancelTOTPSetup() {
  document.getElementById('totp-setup-ui').classList.add('hidden');
  document.getElementById('totp-disabled-ui').classList.remove('hidden');
  document.getElementById('totp-confirm-code').value = '';
}

async function confirmTOTP() {
  const code = document.getElementById('totp-confirm-code').value.replace(/\s/g, '');
  if (code.length !== 6) return toast('Enter the 6-digit code from your app', 'error');
  try {
    await api('POST', '/auth/confirm-totp', { code });
    toast('Two-factor authentication enabled!', 'success');
    S.user.totp_enabled = true;
    document.getElementById('totp-setup-ui').classList.add('hidden');
    document.getElementById('totp-confirm-code').value = '';
    updateTOTPUI();
  } catch (e) { toast(e.message, 'error'); }
}

async function disableTOTP() {
  const pw = document.getElementById('disable-totp-pw').value;
  const code = document.getElementById('disable-totp-code').value.replace(/\s/g, '');
  if (!pw) return toast('Password is required', 'error');
  if (code.length !== 6) return toast('Enter the 6-digit code from your app', 'error');
  try {
    await api('DELETE', '/auth/totp', { password: pw, current_code: code });
    closeModal('modal-disable-totp');
    toast('Two-factor authentication disabled', 'success');
    document.getElementById('disable-totp-pw').value = '';
    document.getElementById('disable-totp-code').value = '';
    S.user.totp_enabled = false;
    updateTOTPUI();
  } catch (e) { toast(e.message, 'error'); }
}

// ── Settings ───────────────────────────────────────────────────────────────────
async function refreshSettingsUser() {
  try {
    S.user = await api('GET', '/auth/me');
    updateSidebar();
    updateVerifyBanner();
  } catch {}
}

async function changePassword() {
  const current = document.getElementById('pw-current').value;
  const nw = document.getElementById('pw-new').value;
  const confirm = document.getElementById('pw-confirm').value;
  if (!current || !nw) return toast('All fields are required', 'error');
  if (nw !== confirm) return toast('Passwords do not match', 'error');
  if (nw.length < 8) return toast('Password must be at least 8 characters', 'error');
  toast('Password change is not yet implemented in this version.', 'info');
}

// ── Modal helpers ──────────────────────────────────────────────────────────────
function openModal(id) {
  document.getElementById(id).classList.remove('hidden');
  if (id === 'modal-create-token') {
    document.getElementById('new-token-result').classList.add('hidden');
    document.getElementById('new-token-btn-row').classList.remove('hidden');
    document.getElementById('new-token-name').value = '';
  }
}
function closeModal(id) { document.getElementById(id).classList.add('hidden'); }
document.querySelectorAll('.modal-backdrop').forEach(el => {
  el.addEventListener('click', e => { if (e.target === el) el.classList.add('hidden'); });
});

// ── Clipboard ──────────────────────────────────────────────────────────────────
function copyText(inputId) {
  const el = document.getElementById(inputId);
  if (!el) return;
  navigator.clipboard.writeText(el.value || el.textContent).then(() => toast('Copied!', 'success'));
}
function copyText2(text) {
  navigator.clipboard.writeText(text).then(() => toast('Copied!', 'success'));
}

// ── Toast ──────────────────────────────────────────────────────────────────────
function toast(msg, type = 'info') {
  const el = document.createElement('div');
  el.className = `toast toast-${type}`;
  const icons = { success: '✓', error: '✕', info: 'ℹ' };
  el.innerHTML = `<span>${icons[type]||'•'}</span><span>${esc(msg)}</span>`;
  document.getElementById('toast-area').appendChild(el);
  setTimeout(() => el.remove(), 4000);
}

// ── Utils ──────────────────────────────────────────────────────────────────────
function esc(s) {
  return String(s ?? '').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;').replace(/'/g,'&#39;');
}

// enc makes one URL path segment or query value from an API name.
function enc(s) {
  return encodeURIComponent(String(s ?? ''));
}

function timeAgo(ts) {
  if (!ts) return '';
  const diff = (Date.now() - new Date(ts)) / 1000;
  if (diff < 60) return 'just now';
  if (diff < 3600) return Math.floor(diff/60) + 'm ago';
  if (diff < 86400) return Math.floor(diff/3600) + 'h ago';
  if (diff < 2592000) return Math.floor(diff/86400) + 'd ago';
  return new Date(ts).toLocaleDateString();
}

function formatBytes(b) {
  if (!b) return '0 B';
  if (b < 1024) return b + ' B';
  if (b < 1048576) return (b/1024).toFixed(1) + ' KB';
  return (b/1048576).toFixed(1) + ' MB';
}

// ── Event wiring ───────────────────────────────────────────────────────────────
// The page has no inline event handlers, because the CSP forbids them. An
// element names its action in a data attribute that holds a JSON array:
// ["functionName", ...arguments]. An argument {"$":"el"} passes the element and
// {"$":"value"} passes its current value. data-click, data-input and
// data-change follow the event of that name; data-enter fires on Enter.
const ACTIONS = {
  switchAuthTab, showLoginForm, doLogin, doTOTPLogin, doRegister, doLogout,
  resendVerification, navigate, onSidebarSearch, filterPackages, loadPackages,
  openPackage, detailTab, openDeprecate, doDeprecate, openModal, closeModal,
  copyText, copyText2, createOrg, openOrgDetail, orgTab, addMember, removeMember,
  createToken, deleteToken, startTOTPSetup, cancelTOTPSetup, confirmTOTP,
  disableTOTP, changePassword, normalizeOrgName, onVisFilterChange,
};

// act returns the data attribute for a generated element. The JSON is escaped
// for an HTML attribute, so no value from the API can end the attribute.
function act(kind, name, ...args) {
  return `data-${kind}="${esc(JSON.stringify([name, ...args]))}"`;
}

function runAction(el, attr) {
  let spec;
  try { spec = JSON.parse(el.getAttribute(attr)); } catch { return; }
  const fn = Array.isArray(spec) && Object.hasOwn(ACTIONS, spec[0]) && ACTIONS[spec[0]];
  if (typeof fn !== 'function') return;
  const args = spec.slice(1).map(a => {
    if (a && typeof a === 'object') return a.$ === 'value' ? el.value : el;
    return a;
  });
  fn(...args);
}

function dispatch(event, attr) {
  if (!(event.target instanceof Element)) return;
  const el = event.target.closest(`[${attr}]`);
  if (el) runAction(el, attr);
}

document.addEventListener('click', e => dispatch(e, 'data-click'));
document.addEventListener('input', e => dispatch(e, 'data-input'));
document.addEventListener('change', e => dispatch(e, 'data-change'));
document.addEventListener('keydown', e => { if (e.key === 'Enter') dispatch(e, 'data-enter'); });

function normalizeOrgName(el) {
  el.value = el.value.toLowerCase().replace(/[^a-z0-9-]/g, '');
}

function onVisFilterChange() {
  filterPackages(document.getElementById('pkg-search').value);
}

// ── Boot ───────────────────────────────────────────────────────────────────────
init();

const $ = (selector) => document.querySelector(selector);
const root = document.documentElement;
const themeButton = $('.theme');
const menuButton = $('.menu');

// A family of curves behind the product screenshot.
function drawRibbons() {
  const svg = $('.ribbons svg');
  for (let i = 0; i < 72; i++) {
    const t = i / 71;
    const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
    const lift = t * t * 285;
    path.setAttribute('d', `M-40 ${210 + lift}
      C 150 ${178 + 460*t} 265 ${660 - lift} 660 ${382 + lift/3}
      S 1195 ${15 + 550*t} 1480 ${203 + lift}`);
    path.setAttribute('stroke', `hsla(${82 + 12*t}, 83%, ${35 + 20*t}%, ${0.24 + 0.22*t})`);
    svg.append(path);
  }
}
function paintTheme() {
  root.dataset.theme = currentTheme();
  const light = root.dataset.theme === 'light';
  themeButton.title = light ? 'Switch to dark theme' : 'Switch to light theme';
  themeButton.setAttribute('aria-label', themeButton.title);
  $('meta[name=theme-color]').content = light ? '#fafbf8' : '#08090a';
  showScreen($('.switches [aria-pressed=true]').dataset.for);
}
drawRibbons();
themeButton.hidden = false;
systemLight.addEventListener('change', () => {
  if (!validTheme(themeChoice)) paintTheme();
});
themeButton.addEventListener('click', () => {
  themeChoice = root.dataset.theme === 'dark' ? 'light' : 'dark';
  paintTheme();
  try { localStorage.setItem('vp-theme', root.dataset.theme); } catch {}
  const url = new URL(location.href);
  if (url.searchParams.has('theme') && url.protocol === 'https:') {
    url.searchParams.set('theme', root.dataset.theme);
    history.replaceState(null, '', url);
  }
});

menuButton.hidden = false;
const menuOpen = () => menuButton.getAttribute('aria-expanded') === 'true';
function setMenu(open) {
  menuButton.setAttribute('aria-expanded', String(open));
  menuButton.querySelector('path').setAttribute('d', open ? 'M4 4l16 16M20 4 4 20' : 'M2 7h20M2 16h20');
}
menuButton.addEventListener('click', event => {
  setMenu(!menuOpen());
  if (menuOpen() && !event.detail) $('#links a').focus({preventScroll:true});
});
document.addEventListener('click', event => {
  if (menuOpen() && !menuButton.contains(event.target)) setMenu(false);
});
document.addEventListener('keydown', event => {
  if (menuOpen() && event.key === 'Escape') {
    setMenu(false);
    menuButton.focus();
  }
});
document.addEventListener('focusin', event => {
  if (menuOpen() && !event.target.closest('header')) setMenu(false);
});

const tour = $('.switches');
const screenImage = $('#screen');
const viewer = $('#viewer');
const screenDescriptions = {
  drivers: screenImage.alt,
  profiles: '3D settings with a frame limit, VSync and power management options',
  presets: 'Cyberpunk 2077’s Balanced community preset compared with the suggested settings, with five changes selected',
  displays: 'Display layout showing GPU scaling options and aspect ratio selected at 3840 × 2160, 120 Hz',
  performance: 'Overlay setup showing frame times, GPU usage and temperature options',
  capture: 'Capture settings with automatic highlights for Counter-Strike 2, Dota 2 and game logs',
  overlay: 'VectorPanel’s full Alt+Z menu with capture, statistics, game filters, Gallery, OBS and Assistant controls',
};
function screenshotPath(key) {
  const name = root.dataset.theme === 'light' ? key + '-light' : key;
  return 'assets/' + name + '.webp';
}
function showScreen(key) {
  screenImage.alt = screenDescriptions[key];
  screenImage.src = screenshotPath(key);
  $('.screen').href = screenImage.src;
  $('#full-menu').href = screenshotPath('overlay');
  if (viewer.open) viewer.querySelector('img').src = screenshotPath(viewer.dataset.screen);
}
paintTheme();

function selectFeature(control) {
  const key = control.dataset.for;
  for (const button of tour.children) {
    button.setAttribute('aria-pressed', String(button === control));
    document.getElementById(button.dataset.for).hidden = button !== control;
  }
  showScreen(key);

  // Keep the controls and the updated screenshot together when scrolling past the tour.
  const shot = screenImage.getBoundingClientRect();
  if (shot.bottom < innerHeight * 0.3) {
    tour.scrollIntoView({block: 'center'});
  }
}
tour.addEventListener('click', event => {
  const control = event.target.closest('button');
  if (control) selectFeature(control);
});
tour.addEventListener('keydown', event => {
  const step = {ArrowLeft: -1, ArrowRight: 1}[event.key];
  if (!step) return;
  event.preventDefault();
  const controls = Array.from(tour.children);
  const next = controls[(controls.indexOf(event.target) + step + controls.length) % controls.length];
  next.focus();
  selectFeature(next);
});
function openScreenshot(event) {
  if (event.ctrlKey || event.metaKey || !viewer.showModal) return;
  event.preventDefault();
  const key = event.currentTarget.id === 'full-menu' ? 'overlay' : tour.querySelector('[aria-pressed=true]').dataset.for;
  viewer.dataset.screen = key;
  const image = viewer.querySelector('img');
  image.src = event.currentTarget.href;
  image.alt = screenDescriptions[key];
  viewer.showModal();
  viewer.querySelector('.pan').scrollTo(0, 0);
}
$('.screen').addEventListener('click', openScreenshot);
$('#full-menu').addEventListener('click', openScreenshot);
viewer.addEventListener('click', event => {
  if (event.target === viewer) viewer.close();
});

if (window.vectorPanelGames?.length) {
  const query = $('#query');
  const editable = $('#editable');
  const results = $('#results');
  query.placeholder = 'Search ' + window.vectorPanelGames.length + ' games';
  const normalize = text => text.toLowerCase().normalize('NFKD').replace(/[^a-z0-9]/g, '');
  function showGames() {
    const needle = normalize(query.value);
    const matches = window.vectorPanelGames.filter(game =>
      (!editable.checked || game.editable) && normalize(game.title).includes(needle));
    $('#result-count').textContent = matches.length + (matches.length === 1 ? ' game' : ' games');
    results.replaceChildren(...matches.map(game => {
      const item = document.createElement('li');
      const label = document.createElement('small');
      label.textContent = game.editable ? 'Direct editing' : 'Guide';
      if (game.editable) label.className = 'direct';
      item.append(game.title, label);
      return item;
    }));
    if (!matches.length) {
      const empty = document.createElement('li');
      empty.textContent = editable.checked
        ? 'No matches. Try another title or include guides.'
        : 'No matches. Try a shorter title.';
      results.append(empty);
    }
    results.scrollTop = 0;
  }
  $('.catalogue').hidden = false;
  query.addEventListener('input', showGames);
  editable.addEventListener('change', showGames);
  showGames();
}

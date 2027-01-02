// The app puts the reason of a failure after the "#", and goes to the dashboard once the server answers.
const put = (id, text) => { document.getElementById(id).textContent = text; };
const show = () => {
  const why = decodeURIComponent(location.hash.slice(1));
  if (!why) return;
  put('state', 'The dashboard server did not start');
  put('why', why);
  put('next', 'Trying again every few seconds.');
};
addEventListener('hashchange', show);
show();
// Only after a second, so that a quick start never flashes it.
setTimeout(() => { if (!location.hash) put('state', 'Starting the dashboard server…'); }, 1000);

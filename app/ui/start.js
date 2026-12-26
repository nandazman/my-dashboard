// The app puts the reason of a failure after the "#", and goes to the dashboard once the server answers.
const show = () => {
  const why = decodeURIComponent(location.hash.slice(1));
  if (!why) return;
  document.getElementById('state').textContent = 'The dashboard server does not answer';
  document.getElementById('why').textContent = `${why} Trying again every few seconds.`;
};
addEventListener('hashchange', show);
show();

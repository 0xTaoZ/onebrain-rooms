// OneBrain has one look; paint it before the app loads so nothing else flashes.
// Kept out of index.html so the page CSP can forbid inline scripts.
document.body.dataset.mode = 'paper';
document.documentElement.style.backgroundColor = '#fbfaf7';
document.documentElement.style.colorScheme = 'light';

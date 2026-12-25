addEventListener('click', event => {
  const link = event.composedPath().find(one => one instanceof Element && one.matches('a[href], area[href]'));
  if (!link) return;
  const to = new URL(link.getAttribute('href'), document.baseURI);
  if (!/^https?:$/.test(to.protocol)) return;
  const base = location.origin + location.pathname.split('/').slice(0, 2).join('/') + '/';
  if (!to.href.startsWith(base)) link.setAttribute('target', '_blank');
}, true);

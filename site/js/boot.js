// Runs in the head before the first paint: marks that scripts run, so the entrance,
// the moments and the scene can hold their start state. The "safe" classes show
// everything after a short time if a module never loads.
(function () {
  var root = document.documentElement;
  root.classList.add('m-enter', 'mo-js', 'sc-js');
  setTimeout(function () { root.classList.add('m-enter-done'); }, 700);
  setTimeout(function () { root.classList.add('mo-safe', 'sc-safe'); }, 2500);
})();

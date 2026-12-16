// getTimes() from SunCalc (https://github.com/mourner/suncalc).
// (c) 2014, Vladimir Agafonkin. BSD-2-Clause license (full text in LICENSE).
// Sun position formulas from http://aa.quae.nl/en/reken/zonpositie.html
(function () {
  "use strict";
  const PI = Math.PI, sin = Math.sin, cos = Math.cos, asin = Math.asin, acos = Math.acos;
  const rad = PI / 180, dayMs = 1000 * 60 * 60 * 24, J1970 = 2440588, J2000 = 2451545, J0 = 0.0009;
  const e = rad * 23.4397; // obliquity of the Earth

  const toJulian = (date) => date.valueOf() / dayMs - 0.5 + J1970;
  const fromJulian = (j) => new Date((j + 0.5 - J1970) * dayMs);
  const toDays = (date) => toJulian(date) - J2000;
  const declination = (l, b) => asin(sin(b) * cos(e) + cos(b) * sin(e) * sin(l));
  const solarMeanAnomaly = (d) => rad * (357.5291 + 0.98560028 * d);
  function eclipticLongitude(M) {
    const C = rad * (1.9148 * sin(M) + 0.02 * sin(2 * M) + 0.0003 * sin(3 * M));
    const P = rad * 102.9372; // perihelion of the Earth
    return M + C + P + PI;
  }
  const julianCycle = (d, lw) => Math.round(d - J0 - lw / (2 * PI));
  const approxTransit = (Ht, lw, n) => J0 + (Ht + lw) / (2 * PI) + n;
  const solarTransitJ = (ds, M, L) => J2000 + ds + 0.0053 * sin(M) - 0.0069 * sin(2 * L);
  const hourAngle = (h, phi, d) => acos((sin(h) - sin(phi) * sin(d)) / (cos(phi) * cos(d)));
  const observerAngle = (height) => (-2.076 * Math.sqrt(height)) / 60;
  function getSetJ(h, lw, phi, dec, n, M, L) {
    const w = hourAngle(h, phi, dec);
    const a = approxTransit(w, lw, n);
    return solarTransitJ(a, M, L);
  }

  // [angle, morning name, evening name]
  const times = [
    [-0.833, "sunrise", "sunset"],
    [-0.3, "sunriseEnd", "sunsetStart"],
    [-6, "dawn", "dusk"],
    [-12, "nauticalDawn", "nauticalDusk"],
    [-18, "nightEnd", "night"],
    [6, "goldenHourEnd", "goldenHour"],
  ];

  function getTimes(date, lat, lng, height = 0) {
    const lw = rad * -lng, phi = rad * lat;
    const dh = observerAngle(height);
    const d = toDays(date);
    const n = julianCycle(d, lw);
    const ds = approxTransit(0, lw, n);
    const M = solarMeanAnomaly(ds);
    const L = eclipticLongitude(M);
    const dec = declination(L, 0);
    const Jnoon = solarTransitJ(ds, M, L);
    const result = { solarNoon: fromJulian(Jnoon), nadir: fromJulian(Jnoon - 0.5) };
    for (const [angle, rise, set] of times) {
      const h0 = (angle + dh) * rad;
      const Jset = getSetJ(h0, lw, phi, dec, n, M, L);
      const Jrise = Jnoon - (Jset - Jnoon);
      result[rise] = fromJulian(Jrise);
      result[set] = fromJulian(Jset);
    }
    return result;
  }

  window.SunCalc = { getTimes };
})();

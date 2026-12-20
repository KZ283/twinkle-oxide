// Speed test of the original Twinkle Tray monitor backend.
//
// It starts the original Monitors.js from the installed app, in the installed Electron runtime,
// as the original electron.js does (child_process.fork). It then sends the same messages as
// src-tauri/examples/bench.rs sends to the Rust backend, and prints one JSON object.
//
// Run with the installed app as a Node runtime (see bench/run.ps1):
//   $env:ELECTRON_RUN_AS_NODE = 1; & "<install>\Twinkle Tray.exe" bench-original.js <install> [rounds] [skipTest] [gapMs]
// Caution: it writes the current brightness back to each DDC/CI monitor. The level does not change.

const path = require("path")
const fs = require("fs")
const { fork } = require("child_process")

const install = process.argv[2]
const rounds = parseInt(process.argv[3] || "20")
// "true": skip the start-up DDC/CI method test. The Rust port does not run that test yet, so
// "true" gives the like-for-like start time.
const skipTest = (process.argv[4] || "true") === "true"
// Idle time in ms before each timed round, not in the time (the same as bench.rs). The original
// sleeps checkVCPWaitMS inside each read, so a gap does not change its times.
const gapMs = parseInt(process.argv[5] || "0")
const rest = () => new Promise(r => setTimeout(r, gapMs))
const appPath = path.join(install, "resources", "app.asar")
const settingsPath = path.join(process.env.APPDATA, "twinkle-tray", "settings.json")
const settingsText = fs.existsSync(settingsPath) ? fs.readFileSync(settingsPath, "utf8") : "{}"
const settings = JSON.parse(settingsText)

const now = () => Number(process.hrtime.bigint()) / 1e6

function stats(v) {
    if (!v.length) return null
    v.sort((a, b) => a - b)
    const pick = q => v[Math.round((v.length - 1) * q)]
    return { n: v.length, min: v[0], median: pick(0.5), p95: pick(0.95), mean: v.reduce((a, b) => a + b, 0) / v.length }
}

async function main() {
    const out = { runtime: { electron: process.versions.electron, node: process.versions.node, v8: process.versions.v8 } }

    // 1. Start the monitor backend: fork, as electron.js startMonitorThread() does.
    let t = now()
    const child = fork(path.join(appPath, "src", "Monitors.js"), ["--isdev=false", "--apppath=" + appPath, "--skiptest=" + skipTest], { silent: true })
    let waiting = {}
    child.on("message", (data) => {
        const w = waiting[data?.type]
        if (w) { delete waiting[data.type]; w(data) }
    })
    const reply = (type) => new Promise(r => { waiting[type] = r })
    await reply("ready")
    out.backendStart = now() - t
    out.startupTest = !skipTest
    child.send({ type: "settings", settings })
    child.send({ type: "localization", localization: { GENERIC_DISPLAY_SINGLE: "Display" } })
    child.send({ type: "wmi-bridge-ok", value: true })

    const refresh = async (fullRefresh) => {
        const t0 = now()
        const p = reply("refreshMonitors")
        child.send({ type: "refreshMonitors", fullRefresh, ddcciType: "default" })
        const r = await p
        return [now() - t0, r.monitors]
    }

    // 2. First full refresh (cold caches).
    const [coldMs, monitors] = await refresh(true)
    out.refreshFirst = coldMs

    // 3. Refresh, as when the panel opens.
    let v = []
    for (let i = 0; i < rounds; i++) { await rest(); v.push((await refresh(false))[0]) }
    out.refreshPanelOpen = stats(v)

    // 4. Full refresh, as after a display change.
    v = []
    for (let i = 0; i < Math.min(rounds, 5); i++) { await rest(); v.push((await refresh(true))[0]) }
    out.refreshFull = stats(v)

    // 5 and 6. DDC/CI read, and write + read back.
    const ddc = Object.values(monitors || {}).filter(m => m.type == "ddcci")
    out.ddcMonitors = ddc.length
    if (ddc.length) {
        const m = ddc[0]
        const key = m.hwid.join("#")
        const getVCP = async () => {
            const t0 = now()
            const p = reply(`getVCP::${key}::16`)
            child.send({ type: "getVCP", monitor: key, code: 16 })
            await p
            return now() - t0
        }
        v = []
        for (let i = 0; i < rounds; i++) { await rest(); v.push(await getVCP()) }
        out.ddcRead = stats(v)
        v = []
        for (let i = 0; i < rounds; i++) {
            await rest()
            const t0 = now()
            child.send({ type: "brightness", brightness: m.brightnessRaw ?? 50, id: m.id })
            await getVCP()
            v.push(now() - t0)
        }
        out.ddcWriteRead = stats(v)
    }
    child.kill()

    // 7. Pure compute: parse the capabilities string with the original parser (@hensm/ddcci).
    const ddcci = require(path.join(appPath, "node_modules", "@hensm", "ddcci"))
    const caps = fs.readFileSync(path.join(__dirname, "..", "capabilities.txt"), "utf8")
    const iters = 20000
    const parsed = Object.keys(ddcci._parseCapabilitiesString(caps) || {}).length
    for (let i = 0; i < 2000; i++) ddcci._parseCapabilitiesString(caps) // JIT warm-up
    t = now()
    let n = 0
    for (let i = 0; i < iters; i++) n += Object.keys(ddcci._parseCapabilitiesString(caps) || {}).length
    out.capsParse = { iterations: iters, codes: parsed, usPerOp: (now() - t) * 1000 / iters }

    // 8. Pure compute: parse the settings file text.
    for (let i = 0; i < 2000; i++) JSON.parse(settingsText)
    t = now()
    for (let i = 0; i < iters; i++) JSON.parse(settingsText)
    out.settingsParse = { iterations: iters, bytes: Buffer.byteLength(settingsText), usPerOp: (now() - t) * 1000 / iters }

    console.log(JSON.stringify(out))
    process.exit(0)
}

main().catch(e => { console.error(e); process.exit(1) })
setTimeout(() => { console.error("timeout"); process.exit(2) }, 10 * 60 * 1000)

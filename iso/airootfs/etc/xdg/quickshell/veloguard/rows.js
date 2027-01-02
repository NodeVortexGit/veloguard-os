// VeloGuardOS — keeps the rows of the Wi-Fi and Bluetooth menus from moving
// under the pointer while the lists update.
.pragma library

function settle(old, fresh, pinned) {
    let last = -1
    old.forEach((row, i) => { if (pinned.indexOf(row.key) >= 0) last = i })
    if (last < 0) return fresh
    const now = new Map(fresh.map(row => [row.key, row]))
    // (Object.assign: QML's engine has no spread in object literals)
    const head = old.slice(0, last + 1).map(row => now.get(row.key) || Object.assign({}, row, { gone: true, on: false, busy: false }))
    const kept = new Set(head.map(row => row.key))
    return head.concat(fresh.filter(row => !kept.has(row.key)))
}

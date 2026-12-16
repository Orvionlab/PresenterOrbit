// JXA. Only address running applications so opening the tab cannot launch a player.
function run(argv) {
    ObjC.import("AppKit")
    let paused = null
    let targeted = false
    for (const id of ["com.spotify.client", "com.apple.Music"]) {
        if (!$.NSRunningApplication.runningApplicationsWithBundleIdentifier(id).count) continue
        const app = Application(id)
        if (argv[0] === id) {
            if (argv[1] === "seek") app.playerPosition = Number(argv[2])
            else app[argv[1]]()
            targeted = true
        } else if (argv.length) continue
        const state = app.playerState()
        if (state !== "playing" && state !== "paused") continue
        const track = app.currentTrack
        const song = {
            source: id,
            playing: state === "playing",
            title: track.name(),
            artist: track.artist(),
            position: app.playerPosition(),
            duration: track.duration() / (id === "com.spotify.client" ? 1000 : 1)
        }
        if (id === "com.spotify.client") {
            try {
                song.artwork = track.artworkUrl()
            } catch {
                // Local tracks may not expose an artwork URL.
            }
        }
        if (song.playing) return JSON.stringify(song)
        paused = song
    }
    if (argv.length && !targeted) throw Error("Player closed")
    return JSON.stringify(paused)
}

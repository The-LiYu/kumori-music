/**
 * @name Kumori CC0 · Emotional Piano
 * @description Resolves one credited public recording through the official Commons file API.
 * @author Kumori Music contributors
 * @version 1.0.0
 * @homepage https://github.com/TheFlyFly/kumori-music
 *
 * Recording: Emotional Piano by triangelx, CC0 1.0.
 * https://freesound.org/people/triangelx/sounds/189175/
 * https://commons.wikimedia.org/wiki/File:Emotional_piano.wav
 */
const { EVENT_NAMES, on, send, request } = globalThis.lx;

on(EVENT_NAMES.request, ({ source, action, info }) => new Promise((resolve, reject) => {
    if (source !== "local" || action !== "musicUrl" ||
        info.type !== null || info.musicInfo.songmid !== "cc0-emotional-piano") {
        return reject(new Error("The demonstration only provides Emotional Piano."));
    }

    request(
        "https://commons.wikimedia.org/w/rest.php/v1/file/File:Emotional_piano.wav",
        { method: "get" },
        (error, response) => {
            if (error) return reject(error);
            const recording = response.body.original;
            if (!recording || recording.mediatype !== "AUDIO" ||
                recording.size !== 2822444 || recording.duration !== 16 ||
                typeof recording.url !== "string") {
                return reject(new Error("The Commons result did not match the credited recording."));
            }
            resolve(recording.url.split("?")[0]);
        }
    );
}));

send(EVENT_NAMES.inited, {
    openDevTools: false,
    sources: { local: {
        name: "Kumori CC0", type: "music", actions: ["musicUrl"], qualitys: []
    } }
});

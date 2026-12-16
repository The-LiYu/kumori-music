// Kumori Music source profile 1. This file is parsed, not executed.
// Emotional Piano (triangelx), original WAV, CC0 1.0.
// https://freesound.org/people/triangelx/sounds/189175/
// https://commons.wikimedia.org/wiki/File:Emotional_piano.wav
KumoriSource.register({
    "api": 1,
    "provider": "kumori-js-cc0-demo",
    "hosts": ["upload.wikimedia.org"],
    "tracks": [
        {
            "track_id": "emotional-piano",
            "title": "Emotional Piano",
            "artist": "triangelx",
            "album": "",
            "version": "commons-original",
            "duration_ms": 16000,
            "sha256": "9661f81d37c59f230b324b830ab68c0482336af3ec117c92e73108ffb4095f15",
            "url": "https://upload.wikimedia.org/wikipedia/commons/7/70/Emotional_piano.wav",
            "allow_download": true
        }
    ]
}, track => track.duration_ms >= 10000 && track.artist === "triangelx");

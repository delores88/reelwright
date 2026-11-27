# Reelwright narrator preset

Reelwright uses Ming's built-in synthetic UK_Charlotte character. The preset contains 192 CAM++ speaker-embedding values derived from Ming's rendering of the reference sentence. The text, seed, model revision and regeneration command are in [the preset](charlotte.preset.json). Supply the reference sentence as UTF-8 in `reference.txt` when running that command.

The source checkpoint is [inclusionAI/Ming-3.0-tts-0.5B at e5bd8da](https://huggingface.co/inclusionAI/Ming-3.0-tts-0.5B/blob/e5bd8da31ecf1b9276cdbdda821fa891068f1368/README.md). The recipe that identifies the cached anchor is version 1.0 of `get_anchor`. The retained reference implementation is `tts_ming.py` version 1.1. Its digest is included to identify the script used to inspect the recipe. The model card credits [CAM++](https://modelscope.cn/models/iic/speech_campplus_sv_zh-cn_16k-common) for embedding extraction.

Distribute this preset under MIT with the [upstream copyright and permission notice](MING-LICENSE.txt). The [model card](https://huggingface.co/inclusionAI/Ming-3.0-tts-0.5B) documents legitimate creative use of its built-in characters and calls for labeling synthetic speech where listeners could mistake it for a real recording. The [inference repository license](https://github.com/inclusionAI/Ming-3.0-tts/blob/e999c39fa676722aaa9ea29b5aa19a90525b271f/LICENSE) supplies the notice.

The SHA-256 of the complete 5,642-byte preset is `b5f1a7d532b9a9003fe175ef97043abe2a787ff3076f6fbd59d5f1c0788849e7`. Every number matches Reelwright's original seed-7 anchor. The 768 bytes consumed as little-endian float32 values hash to `bb514bb2f85a535c24c4a7fc2a46189f0f419faf0b2d13c7c215086fffd1b039`. [Comparison receipt](../../spikes/first-launch/charlotte-proof.json)

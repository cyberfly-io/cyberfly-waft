# Local inference in CyberFly Waft

Open **Settings → Local inference**. Enter a prompt and choose **Generate text** or **Embed text**. A local request does not enroll the device as a remote worker. Waft permits one foreground inference request at a time. Network worker acceptance and automatic resource sharing are separate release gates.

## Desktop

Use the CPU build of llama.cpp (tested with b12977). In two terminals, run the commands below with the absolute path to the llama-server executable. Python 3.11 or later is used only for setup and launching the service.

~~~sh
python tools/edge_models.py gemma-4-e4b-it-qat ./models --serve /path/to/llama-server
python tools/edge_models.py embeddinggemma-2 ./models --serve /path/to/llama-server
~~~

The tool verifies pinned model digests before each launch. The chat worker listens on loopback port 18741 and the embedding worker on 18742. Stop the workers with Ctrl+C. Model loading and generation can take longer than a minute on a CPU.

### Desktop speech and text recognition

The local inference screen offers Mithi Tiny and Supertonic 3 speech (English) and PP-OCRv5/v6 text-line recognition. Enter text for speech or the path of a cropped line image for OCR. The app saves generated WAVs under its local data directory and can open them in the system audio player. Weights download on first use and are verified against the pinned size and SHA-256 before execution. Prompts and images stay on the desktop. Python 3.11 or newer with pip and venv must be on PATH. The first OCR or Mithi run installs a private runtime under the app data directory.

For a developer build, run `python tools/desktop/build_speech.py target/debug --debug` alongside `cargo build -p cyberfly-app`. The speech helper ships beside the app. For text generation and embeddings, place the native llama.cpp server distribution under `llama-runtime/` beside the app, or set `CYBERFLY_LLAMA_SERVER`.

## Android development build

From the workspace root, prepare the LiteRT-LM C SDK and native Android libraries. Use a private SDK directory. Keep the SDK's LICENSE and licenses directory when redistributing the libraries. The preparation tool verifies the SDK archive SHA-256 before extraction.

~~~sh
python tools/prepare_litert.py /absolute/path/to/litert-sdk
export LITERT_LM_SDK=/absolute/path/to/litert-sdk
python tools/edge_models.py gemma-4-E2B-it-litert-lm ./models
python tools/edge_models.py embeddinggemma-2-text-270m ./models
cd crates/cyberfly-app
cargo waft build apk --debug
~~~

Use Waft's Android SDK, Android NDK and Java prerequisites. Install the debug APK on a test device. To provision a debuggable build, copy the two verified model files into the app-private directory from a host with adb. Run these commands from the workspace root.

~~~sh
adb shell run-as io.cyberfly.node mkdir -p files/models
for file in gemma-4-E2B-it.litertlm embeddinggemma-2-text-270m.litertlm; do
  adb push "./models/$file" "/data/local/tmp/$file"
  adb shell run-as io.cyberfly.node cp "/data/local/tmp/$file" "files/models/$file"
  adb shell rm "/data/local/tmp/$file"
done
~~~

The Android binding verifies the SHA-256 of the selected app-private model before opening it. It runs the CPU engine on a blocking worker and releases native objects before returning. This path handles text only. An embedding result reports the vector dimension and its first eight components in Settings.

## Runtime acceptance

The Rust example exercises the same runtime calls as Settings. For example:

~~~sh
cargo run -p cyberfly-node --example local_inference -- desktop-chat 'Reply with one word: hello'
cargo run -p cyberfly-node --example local_inference -- desktop-embed 'Chennai weather'
cargo run -p cyberfly-node --features litert-lm --example local_inference -- litert-embed 'Chennai weather' /private/models
~~~

The LiteRT example can also run against the SDK's Windows x64 DLL when its bin directory is on PATH. Both LiteRT models produced real outputs on Windows x64. The desktop GGUF chat model returned “Hello” and the embedding model returned 768 dimensions with L2 norm 1.000000. Physical Android inference, thermal behavior, safe cancellation under load and remote scheduling remain unverified.

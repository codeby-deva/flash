const ChatCompletions = require("./chat-completions");
const { ready, transcribe } = require("./local-services");
const { normalizeBaseUrl, chatCompletionsPath } = require("./gateway-url");
const { validModel, hasCapability } = require("./providers");

const base = "https://ai-gateway.vercel.sh/v1";
async function gatewayModels(request = fetch) {
  const response = await request(base + "/models", {
    signal: AbortSignal.timeout(8000),
    redirect: "error",
  });
  if (!response.ok) throw Error("Vercel AI Gateway model list unavailable.");
  const { data } = await response.json();
  return data
    .filter(
      (m) =>
        validModel("vercel", m?.id) &&
        m.type === "language" &&
        hasCapability(m.modalities?.input, "image") &&
        hasCapability(m.modalities?.output, "text") &&
        (m.supported_parameters == null
          ? hasCapability(m.tags, "tool-use")
          : hasCapability(m.supported_parameters, "tools")) &&
        !/(?:-|:|\/)batch$/.test(m.id),
    )
    .map(({ id }) => ({ id }))
    .sort((a, b) => a.id.localeCompare(b.id));
}

class WhisperGateway extends ChatCompletions {
  static rate = 16000;

  constructor(...args) {
    super(...args);
    this.speech.useLocalTranscription(
      (audio, signal) =>
        transcribe(audio, this.request, signal, this.language, this.tr),
      this.partial && ((text) => this.partial(text)),
    );
  }
  voiceReady() {
    return ready("whisper", this.request);
  }
}
// Short answers matter more than long thinking for one click at a time.
const quick = (model) =>
  ["google/gemini-3.5-flash", "google/gemini-4-neon"].includes(model) ||
  model?.startsWith("openai/gpt-6")
    ? { reasoning: { effort: "low" } }
    : {};
class Vercel extends WhisperGateway {
  static stream = true;
  static label = "Vercel AI Gateway";
  static endpoint = base + "/chat/completions";
  options() {
    return quick(this.model);
  }
}

class CustomGateway extends WhisperGateway {
  static label = "Custom gateway";

  constructor(key, options, request) {
    super(key, options, request);
    const root = normalizeBaseUrl(options.baseUrl);
    this.endpoint = root + chatCompletionsPath(root);
    // Arena documents streaming, so its answers can appear as they're written.
    // Other servers may not support it, and there's no way to tell.
    this.streams = new URL(root).hostname === "api.arena.ai";
  }
  options() {
    return this.streams ? { stream: true } : {};
  }
}

module.exports = {
  Vercel,
  CustomGateway,
  WhisperGateway,
  gatewayModels,
  quick,
};

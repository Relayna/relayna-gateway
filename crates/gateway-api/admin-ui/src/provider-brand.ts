/// <reference types="vite/client" />

import openAiLight from "./assets/providers/openai-light.svg?inline";
import openAiDark from "./assets/providers/openai-dark.svg?inline";
import anthropicLight from "./assets/providers/anthropic-light.svg?inline";
import anthropicDark from "./assets/providers/anthropic-dark.svg?inline";
import foundryIcon from "./assets/providers/azure-foundry.svg?inline";
import liteLlmIcon from "./assets/providers/litellm.svg?inline";
import vllmIcon from "./assets/providers/vllm.svg?inline";
import sglangIcon from "./assets/providers/sglang.svg?inline";
import ollamaIcon from "./assets/providers/ollama.svg?inline";
import ollamaDarkIcon from "./assets/providers/ollama-dark.svg?inline";
import relaynaLight from "../../../../docs/assets/brand/logos/mark-small-light.svg?inline";
import relaynaDark from "../../../../docs/assets/brand/logos/mark-small-dark.svg?inline";

export const providerCatalog: Record<string, { label: string; light: string; dark?: string }> = {
  "openai-compatible": { label: "OpenAI", light: openAiLight, dark: openAiDark },
  anthropic: { label: "Anthropic", light: anthropicLight, dark: anthropicDark },
  "azure-foundry": { label: "Azure Foundry", light: foundryIcon },
  vllm: { label: "vLLM", light: vllmIcon },
  sglang: { label: "SGLang", light: sglangIcon },
  ollama: { label: "Ollama", light: ollamaIcon, dark: ollamaDarkIcon },
  litellm: { label: "LiteLLM", light: liteLlmIcon },
  "internal-service": { label: "Internal service", light: relaynaLight, dark: relaynaDark },
};

export function providerBrand(provider: string) {
  return Object.hasOwn(providerCatalog, provider)
    ? providerCatalog[provider]
    : { ...providerCatalog["internal-service"], label: provider };
}

export function providerName(provider: string) {
  return providerBrand(provider).label;
}

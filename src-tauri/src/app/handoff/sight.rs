//! Which local models take a picture, from their names alone. Ollama and LM
//! Studio could say, but asking them would contact a model server before the
//! person agrees to it. A name not known here gets text. The launcher
//! variable can say otherwise in both directions.

/// Families whose every size takes pictures, as Ollama and LM Studio spell them.
const FAMILIES: [&str; 17] = [
    "bakllava",
    "gemma-4",
    "gemma4",
    "internvl",
    "llama-4",
    "llama4",
    "llava",
    "minicpm-o",
    "minicpm-v",
    "ministral-3",
    "mistral-small-3.1",
    "mistral-small-3.2",
    "mistral-small3.1",
    "mistral-small3.2",
    "moondream",
    "pixtral",
    "qwen3.5",
];

pub(super) fn accepts_images(model: &str) -> bool {
    let name = model.rsplit('/').next().unwrap_or(model).to_ascii_lowercase();
    let mut words = name.split(|c: char| !c.is_ascii_alphanumeric());
    if FAMILIES.iter().any(|family| name.starts_with(family)) || name.contains("vision") {
        return true;
    }
    // The two smallest sizes of this one family read text only.
    if name.starts_with("gemma3") || name.starts_with("gemma-3") {
        let small = words.any(|word| matches!(word, "1b" | "270m"));
        return !small && !name.starts_with("gemma3n") && !name.starts_with("gemma-3n");
    }
    // Vision-language models name themselves so: qwen3-vl, qwen2.5vl.
    words.any(|word| word.trim_start_matches(|c: char| c.is_ascii_digit()) == "vl")
}

#[cfg(test)]
mod tests {
    use super::accepts_images;

    #[test]
    fn a_name_alone_tells_which_local_models_take_pictures() {
        for model in [
            "qwen3-vl",
            "qwen3-vl:8b",
            "qwen2.5vl:7b",
            "qwen/qwen2.5-vl-7b",
            "Qwen/Qwen3-VL-4B-Instruct-GGUF",
            "gemma3",
            "gemma3:4b-it-qat",
            "google/gemma-3-12b",
            "gemma4:e4b",
            "llama3.2-vision:11b",
            "library/llava:13b",
            "minicpm-v:8b",
            "moondream",
            "mistralai/mistral-small-3.2",
            "qwen3.5:9b",
        ] {
            assert!(accepts_images(model), "{model}");
        }
        for model in [
            "",
            "offline-check",
            "llama3.2",
            "qwen3:8b",
            "qwen2.5-coder:7b",
            "gemma3:1b",
            "gemma3:270m",
            "google/gemma-3-1b-it",
            "gemma3n:e4b",
            "gpt-oss:20b",
            "vlad-7b",
            "mistral-small:24b",
            // A path is not a name.
            "llava/text-only",
        ] {
            assert!(!accepts_images(model), "{model}");
        }
    }
}

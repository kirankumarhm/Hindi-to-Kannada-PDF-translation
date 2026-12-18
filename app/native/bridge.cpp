#include <algorithm>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

#include <ctranslate2/translator.h>
#include <sentencepiece_processor.h>
#include <unicode/translit.h>
#include <unicode/unistr.h>
#include <unicode/utypes.h>

struct TranslationEngine {
    sentencepiece::SentencePieceProcessor hindi_tokenizer;
    sentencepiece::SentencePieceProcessor english_tokenizer;
    std::unique_ptr<ctranslate2::Translator> indic_to_english;
    std::unique_ptr<ctranslate2::Translator> english_to_indic;
    std::unique_ptr<icu::Transliterator> devanagari_to_kannada;

    TranslationEngine(const std::string& model_root) {
        const auto hindi_model = model_root + "/indic-en-int8";
        const auto english_model = model_root + "/en-indic-int8";
        auto status = hindi_tokenizer.Load(hindi_model + "/vocab/model.SRC");
        if (!status.ok()) {
            throw std::runtime_error("Hindi tokenizer load failed: " + std::string(status.message()));
        }
        status = english_tokenizer.Load(english_model + "/vocab/model.SRC");
        if (!status.ok()) {
            throw std::runtime_error("English tokenizer load failed: " + std::string(status.message()));
        }

        indic_to_english = std::make_unique<ctranslate2::Translator>(
            hindi_model, ctranslate2::Device::CPU, ctranslate2::ComputeType::INT8);
        english_to_indic = std::make_unique<ctranslate2::Translator>(
            english_model, ctranslate2::Device::CPU, ctranslate2::ComputeType::INT8);

        UErrorCode status_code = U_ZERO_ERROR;
        devanagari_to_kannada.reset(icu::Transliterator::createInstance(
            icu::UnicodeString::fromUTF8("Devanagari-Kannada"), UTRANS_FORWARD, status_code));
        if (U_FAILURE(status_code) || !devanagari_to_kannada) {
            throw std::runtime_error("Could not initialize ICU Devanagari-Kannada transliteration");
        }
    }
};

static void set_error(char** error, const std::string& message) {
    if (!error) return;
    *error = static_cast<char*>(std::malloc(message.size() + 1));
    if (*error) std::memcpy(*error, message.c_str(), message.size() + 1);
}

static std::string reconstruct(const std::vector<std::string>& tokens) {
    std::string joined;
    for (const auto& token : tokens) joined += token;

    std::string output;
    output.reserve(joined.size());
    for (std::size_t index = 0; index < joined.size();) {
        if (joined.compare(index, 3, "\xE2\x96\x81") == 0) {
            output.push_back(' ');
            index += 3;
        } else {
            output.push_back(joined[index++]);
        }
    }

    const auto first = output.find_first_not_of(" \t\r\n");
    if (first == std::string::npos) return {};
    const auto last = output.find_last_not_of(" \t\r\n");
    return output.substr(first, last - first + 1);
}

static bool begins_word(const std::string& piece) {
    return piece.compare(0, 3, "\xE2\x96\x81") == 0;
}

static std::string translate_stage(
    ctranslate2::Translator& model,
    sentencepiece::SentencePieceProcessor& tokenizer,
    const std::string& text,
    const std::string& source_language,
    const std::string& target_language
) {
    std::vector<std::string> pieces;
    const auto status = tokenizer.Encode(text, &pieces);
    if (!status.ok()) throw std::runtime_error("SentencePiece encoding failed: " + std::string(status.message()));
    if (pieces.empty()) return {};

    constexpr std::size_t max_pieces = 145;
    constexpr std::size_t max_decoding = 256;
    std::string result;

    for (std::size_t begin = 0; begin < pieces.size();) {
        std::size_t end = std::min(begin + max_pieces, pieces.size());
        if (end < pieces.size()) {
            while (end > begin + 1 && !begins_word(pieces[end])) --end;
        }

        std::vector<std::string> tagged{source_language, target_language};
        tagged.insert(tagged.end(), pieces.begin() + begin, pieces.begin() + end);
        ctranslate2::TranslationOptions options;
        options.beam_size = 5;
        options.max_input_length = 160;
        options.max_decoding_length = max_decoding;
        auto batch = model.translate_batch({tagged}, options);
        if (batch.empty()) throw std::runtime_error("Translation model returned no output");
        const auto& tokens = batch.front().output();
        if (tokens.empty() || tokens.size() >= max_decoding) {
            throw std::runtime_error("Translation returned empty or possibly truncated output");
        }
        if (!result.empty()) result.push_back(' ');
        result += reconstruct(tokens);
        begin = end;
    }
    return result;
}

static std::string translate_text(
    TranslationEngine& engine,
    const char* input,
    const char* source_language
) {
    const std::string source(input ? input : "");
    const std::string language(source_language ? source_language : "");
    if (source.empty()) return {};

    std::string indic;
    if (language == "eng_Latn") {
        indic = translate_stage(*engine.english_to_indic, engine.english_tokenizer,
                                source, "eng_Latn", "kan_Knda");
    } else if (language == "hin_Deva" || language == "san_Deva") {
        const auto english_text = translate_stage(*engine.indic_to_english, engine.hindi_tokenizer,
                                                  source, language, "eng_Latn");
        indic = translate_stage(*engine.english_to_indic, engine.english_tokenizer,
                                english_text, "eng_Latn", "kan_Knda");
    } else {
        throw std::runtime_error("Unsupported source language tag: " + language);
    }

    icu::UnicodeString output = icu::UnicodeString::fromUTF8(indic);
    engine.devanagari_to_kannada->transliterate(output);
    std::string kannada;
    output.toUTF8String(kannada);
    return kannada;
}

extern "C" {

void* standalone_engine_create(const char* model_root, char** error) {
    if (error) *error = nullptr;
    try {
        if (!model_root || !*model_root) throw std::runtime_error("Model directory is empty");
        return new TranslationEngine(model_root);
    } catch (const std::exception& exception) {
        set_error(error, exception.what());
        return nullptr;
    } catch (...) {
        set_error(error, "Unknown model initialization error");
        return nullptr;
    }
}

char* standalone_translate(void* handle, const char* input, const char* source_language, char** error) {
    if (error) *error = nullptr;
    try {
        if (!handle) throw std::runtime_error("Translation engine is null");
        if (!input) throw std::runtime_error("Translation input is null");
        if (!source_language) throw std::runtime_error("Translation source language is null");
        const auto output = translate_text(
            *static_cast<TranslationEngine*>(handle), input, source_language);
        auto* result = static_cast<char*>(std::malloc(output.size() + 1));
        if (!result) throw std::runtime_error("Could not allocate translation output");
        std::memcpy(result, output.c_str(), output.size() + 1);
        return result;
    } catch (const std::exception& exception) {
        set_error(error, exception.what());
        return nullptr;
    } catch (...) {
        set_error(error, "Unknown translation error");
        return nullptr;
    }
}

void standalone_engine_destroy(void* handle) {
    delete static_cast<TranslationEngine*>(handle);
}

void standalone_free_string(char* value) {
    std::free(value);
}

}
#include <cairo-pdf.h>
#include <pango/pangocairo.h>

#include <cstdlib>
#include <cstring>
#include <exception>
#include <stdexcept>
#include <string>
#include <vector>

struct StandalonePdfWriter {
    cairo_surface_t* surface;
    cairo_t* context;
    double width;
    double height;
    double margin;
    double font_size;
    bool finished = false;

    StandalonePdfWriter(const char* path, double page_width, double page_height,
                        double page_margin, double requested_font_size)
        : surface(cairo_pdf_surface_create(path, page_width, page_height)),
          context(nullptr), width(page_width), height(page_height), margin(page_margin),
          font_size(requested_font_size) {
        if (cairo_surface_status(surface) != CAIRO_STATUS_SUCCESS) {
            throw std::runtime_error(cairo_status_to_string(cairo_surface_status(surface)));
        }
        context = cairo_create(surface);
        if (cairo_status(context) != CAIRO_STATUS_SUCCESS) {
            throw std::runtime_error(cairo_status_to_string(cairo_status(context)));
        }
        cairo_pdf_surface_set_metadata(surface, CAIRO_PDF_METADATA_TITLE, "Kannada Translation");
    }

    ~StandalonePdfWriter() {
        if (context) cairo_destroy(context);
        if (surface) cairo_surface_destroy(surface);
    }
};

struct LayoutLine {
    PangoLayoutLine* line;
    int top;
    int bottom;
    int baseline;
};

static void set_error(char** error, const std::string& message) {
    if (!error) return;
    *error = static_cast<char*>(std::malloc(message.size() + 1));
    if (*error) std::memcpy(*error, message.c_str(), message.size() + 1);
}

extern "C" {

void* standalone_pdf_create(const char* path, double font_size, char** error) {
    if (error) *error = nullptr;
    try {
        if (!path || !*path) throw std::runtime_error("Output PDF path is empty");
        if (font_size < 7.0 || font_size > 36.0) throw std::runtime_error("Font size must be 7-36 pt");
        return new StandalonePdfWriter(path, 595.276, 841.890, 56.693, font_size);
    } catch (const std::exception& exception) {
        set_error(error, exception.what());
        return nullptr;
    } catch (...) {
        set_error(error, "Unknown PDF creation error");
        return nullptr;
    }
}

int standalone_pdf_add_page(void* handle, const char* text, char** error) {
    if (error) *error = nullptr;
    PangoLayout* layout = nullptr;
    PangoFontDescription* font = nullptr;
    PangoLayoutIter* iterator = nullptr;
    try {
        if (!handle || !text) throw std::runtime_error("PDF writer or text is null");
        auto& writer = *static_cast<StandalonePdfWriter*>(handle);
        if (writer.finished) throw std::runtime_error("PDF writer is finalized");

        layout = pango_cairo_create_layout(writer.context);
        if (!layout) throw std::runtime_error("Could not create Pango layout");
        pango_cairo_context_set_resolution(pango_layout_get_context(layout), 72.0);
        font = pango_font_description_new();
        pango_font_description_set_family(font, "Noto Sans Kannada");
        pango_font_description_set_size(font, static_cast<int>(writer.font_size * PANGO_SCALE));
        pango_layout_set_font_description(layout, font);
        pango_layout_set_width(layout, static_cast<int>((writer.width - 2 * writer.margin) * PANGO_SCALE));
        pango_layout_set_wrap(layout, PANGO_WRAP_WORD_CHAR);
        pango_layout_set_spacing(layout, 3 * PANGO_SCALE);
        pango_layout_set_text(layout, text, -1);

        std::vector<LayoutLine> lines;
        iterator = pango_layout_get_iter(layout);
        if (!iterator) throw std::runtime_error("Could not iterate PDF text layout");
        do {
            auto* line = pango_layout_iter_get_line_readonly(iterator);
            if (!line) continue;
            PangoRectangle ink;
            PangoRectangle logical;
            pango_layout_iter_get_line_extents(iterator, &ink, &logical);
            lines.push_back({line, logical.y, logical.y + logical.height,
                             pango_layout_iter_get_baseline(iterator)});
        } while (pango_layout_iter_next_line(iterator));
        pango_layout_iter_free(iterator);
        iterator = nullptr;

        const int available = static_cast<int>((writer.height - 2 * writer.margin) * PANGO_SCALE);
        int page_top = lines.empty() ? 0 : lines.front().top;
        int page_lines = 0;
        cairo_set_source_rgb(writer.context, 0.08, 0.08, 0.08);
        for (const auto& line : lines) {
            if (page_lines && line.bottom - page_top > available) {
                cairo_show_page(writer.context);
                if (cairo_status(writer.context) != CAIRO_STATUS_SUCCESS) {
                    throw std::runtime_error(cairo_status_to_string(cairo_status(writer.context)));
                }
                page_top = line.top;
                page_lines = 0;
            }
            cairo_move_to(writer.context, writer.margin,
                          writer.margin + static_cast<double>(line.baseline - page_top) / PANGO_SCALE);
            pango_cairo_show_layout_line(writer.context, line.line);
            ++page_lines;
        }
        cairo_show_page(writer.context);

        pango_font_description_free(font);
        font = nullptr;
        g_object_unref(layout);
        layout = nullptr;
        if (cairo_status(writer.context) != CAIRO_STATUS_SUCCESS) {
            throw std::runtime_error(cairo_status_to_string(cairo_status(writer.context)));
        }
        return 0;
    } catch (const std::exception& exception) {
        if (iterator) pango_layout_iter_free(iterator);
        if (font) pango_font_description_free(font);
        if (layout) g_object_unref(layout);
        set_error(error, exception.what());
        return -1;
    } catch (...) {
        if (iterator) pango_layout_iter_free(iterator);
        if (font) pango_font_description_free(font);
        if (layout) g_object_unref(layout);
        set_error(error, "Unknown PDF page error");
        return -1;
    }
}

int standalone_pdf_finish(void* handle, char** error) {
    if (error) *error = nullptr;
    try {
        if (!handle) throw std::runtime_error("PDF writer is null");
        auto& writer = *static_cast<StandalonePdfWriter*>(handle);
        if (!writer.finished) {
            cairo_surface_finish(writer.surface);
            writer.finished = true;
        }
        if (cairo_surface_status(writer.surface) != CAIRO_STATUS_SUCCESS) {
            throw std::runtime_error(cairo_status_to_string(cairo_surface_status(writer.surface)));
        }
        return 0;
    } catch (const std::exception& exception) {
        set_error(error, exception.what());
        return -1;
    } catch (...) {
        set_error(error, "Unknown PDF finalization error");
        return -1;
    }
}

void standalone_pdf_destroy(void* handle) {
    delete static_cast<StandalonePdfWriter*>(handle);
}

void standalone_free_error(char* error) {
    std::free(error);
}

}
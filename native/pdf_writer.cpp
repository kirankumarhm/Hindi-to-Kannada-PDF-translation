#include <cairo-pdf.h>
#include <pango/pangocairo.h>

#include <algorithm>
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

struct CairoSurfaceGuard {
    cairo_surface_t* surface = nullptr;
    ~CairoSurfaceGuard() {
        if (surface) cairo_surface_destroy(surface);
    }
};

static void set_error(char** error, const std::string& message) {
    if (!error) return;
    *error = static_cast<char*>(std::malloc(message.size() + 1));
    if (*error) std::memcpy(*error, message.c_str(), message.size() + 1);
}

static void check_cairo_status(cairo_t* context) {
    const auto status = cairo_status(context);
    if (status != CAIRO_STATUS_SUCCESS) {
        throw std::runtime_error(cairo_status_to_string(status));
    }
}

static double draw_png_fitted(
    StandalonePdfWriter& writer,
    const char* png_path,
    double top_y,
    double max_height,
    bool center_vertically
) {
    if (!png_path || !*png_path) throw std::runtime_error("Image path is empty");
    CairoSurfaceGuard guard;
    guard.surface = cairo_image_surface_create_from_png(png_path);
    const auto status = cairo_surface_status(guard.surface);
    if (status != CAIRO_STATUS_SUCCESS) {
        throw std::runtime_error(std::string("Could not load PNG image: ") +
                                 cairo_status_to_string(status));
    }
    const int img_w = cairo_image_surface_get_width(guard.surface);
    const int img_h = cairo_image_surface_get_height(guard.surface);
    if (img_w <= 0 || img_h <= 0) {
        throw std::runtime_error("PNG image has invalid dimensions");
    }

    const double max_w = writer.width - 2.0 * writer.margin;
    const double scale_w = max_w / static_cast<double>(img_w);
    const double scale_h = max_height / static_cast<double>(img_h);
    // Avoid blowing up small inline images past their natural 72 DPI size.
    double scale = std::min(scale_w, scale_h);
    if (scale > 1.0) scale = 1.0;

    const double draw_w = static_cast<double>(img_w) * scale;
    const double draw_h = static_cast<double>(img_h) * scale;
    const double draw_x = writer.margin + (max_w - draw_w) * 0.5;
    const double draw_y = center_vertically ? top_y + (max_height - draw_h) * 0.5 : top_y;

    cairo_save(writer.context);
    cairo_translate(writer.context, draw_x, draw_y);
    cairo_scale(writer.context, scale, scale);
    cairo_set_source_surface(writer.context, guard.surface, 0.0, 0.0);
    cairo_paint(writer.context);
    cairo_restore(writer.context);
    check_cairo_status(writer.context);
    return draw_h;
}

static void render_text_from(
    StandalonePdfWriter& writer,
    const char* text,
    double start_y
) {
    if (!text || !*text) return;

    PangoFontMap* font_map = nullptr;
    PangoContext* pango_context = nullptr;
    PangoLayout* layout = nullptr;
    PangoFontDescription* font = nullptr;
    PangoLayoutIter* iterator = nullptr;
    try {
        // Use the Fontconfig/FreeType backend when available so Kannada conjuncts and
        // word spaces shape cleanly on macOS PDF surfaces (CoreText mis-spaces them).
        font_map = pango_cairo_font_map_new_for_font_type(CAIRO_FONT_TYPE_FT);
        if (font_map) {
            pango_context = pango_font_map_create_context(font_map);
            pango_cairo_update_context(writer.context, pango_context);
            layout = pango_layout_new(pango_context);
        } else {
            layout = pango_cairo_create_layout(writer.context);
        }
        if (!layout) throw std::runtime_error("Could not create Pango layout");
        pango_cairo_context_set_resolution(pango_layout_get_context(layout), 72.0);
        font = pango_font_description_new();
        pango_font_description_set_family(font, "Noto Sans Kannada");
        pango_font_description_set_size(font, static_cast<int>(writer.font_size * PANGO_SCALE));
        pango_layout_set_font_description(layout, font);
        pango_layout_set_width(layout, static_cast<int>((writer.width - 2 * writer.margin) * PANGO_SCALE));
        pango_layout_set_wrap(layout, PANGO_WRAP_WORD);
        // Extra vertical spacing prevents stacked Kannada conjuncts (ottaksharas) from colliding.
        const int line_spacing = static_cast<int>(writer.font_size * 0.45 * PANGO_SCALE);
        pango_layout_set_spacing(layout, line_spacing);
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

        const double full_available = writer.height - 2 * writer.margin;
        double current_margin_top = start_y;
        int available = static_cast<int>((writer.height - writer.margin - current_margin_top) * PANGO_SCALE);
        int page_top = lines.empty() ? 0 : lines.front().top;
        int page_lines = 0;
        cairo_set_source_rgb(writer.context, 0.08, 0.08, 0.08);
        for (const auto& line : lines) {
            if (line.bottom - page_top > available && (page_lines > 0 || current_margin_top > writer.margin)) {
                cairo_show_page(writer.context);
                check_cairo_status(writer.context);
                current_margin_top = writer.margin;
                available = static_cast<int>(full_available * PANGO_SCALE);
                page_top = line.top;
                page_lines = 0;
            }
            cairo_move_to(writer.context, writer.margin,
                          current_margin_top + static_cast<double>(line.baseline - page_top) / PANGO_SCALE);
            pango_cairo_show_layout_line(writer.context, line.line);
            ++page_lines;
        }
        pango_font_description_free(font);
        font = nullptr;
        g_object_unref(layout);
        layout = nullptr;
        if (pango_context) {
            g_object_unref(pango_context);
            pango_context = nullptr;
        }
        if (font_map) {
            g_object_unref(font_map);
            font_map = nullptr;
        }
        check_cairo_status(writer.context);
    } catch (...) {
        if (iterator) pango_layout_iter_free(iterator);
        if (font) pango_font_description_free(font);
        if (layout) g_object_unref(layout);
        if (pango_context) g_object_unref(pango_context);
        if (font_map) g_object_unref(font_map);
        throw;
    }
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
    try {
        if (!handle || !text) throw std::runtime_error("PDF writer or text is null");
        auto& writer = *static_cast<StandalonePdfWriter*>(handle);
        if (writer.finished) throw std::runtime_error("PDF writer is finalized");

        render_text_from(writer, text, writer.margin);
        cairo_show_page(writer.context);
        check_cairo_status(writer.context);
        return 0;
    } catch (const std::exception& exception) {
        set_error(error, exception.what());
        return -1;
    } catch (...) {
        set_error(error, "Unknown PDF page error");
        return -1;
    }
}

int standalone_pdf_add_image_page(void* handle, const char* png_path, char** error) {
    if (error) *error = nullptr;
    try {
        if (!handle || !png_path) throw std::runtime_error("PDF writer or image path is null");
        auto& writer = *static_cast<StandalonePdfWriter*>(handle);
        if (writer.finished) throw std::runtime_error("PDF writer is finalized");

        const double available = writer.height - 2.0 * writer.margin;
        draw_png_fitted(writer, png_path, writer.margin, available, true);
        cairo_show_page(writer.context);
        check_cairo_status(writer.context);
        return 0;
    } catch (const std::exception& exception) {
        set_error(error, exception.what());
        return -1;
    } catch (...) {
        set_error(error, "Unknown PDF image page error");
        return -1;
    }
}

int standalone_pdf_add_page_with_images(
    void* handle,
    const char* text,
    const char* const* image_paths,
    int image_count,
    char** error
) {
    if (error) *error = nullptr;
    try {
        if (!handle) throw std::runtime_error("PDF writer is null");
        auto& writer = *static_cast<StandalonePdfWriter*>(handle);
        if (writer.finished) throw std::runtime_error("PDF writer is finalized");

        const double content_h = writer.height - 2.0 * writer.margin;
        const double image_gap = 12.0;
        const double max_inline_h = content_h * 0.55;
        double cursor_y = writer.margin;
        bool drew_on_page = false;

        for (int i = 0; i < image_count; ++i) {
            if (!image_paths || !image_paths[i] || !*image_paths[i]) continue;
            double remaining = writer.height - writer.margin - cursor_y;
            if (drew_on_page && remaining < 120.0) {
                cairo_show_page(writer.context);
                check_cairo_status(writer.context);
                cursor_y = writer.margin;
                remaining = content_h;
                drew_on_page = false;
            }
            const double allowed_h = std::min(remaining, max_inline_h);
            const double drawn_h = draw_png_fitted(writer, image_paths[i], cursor_y, allowed_h, false);
            cursor_y += drawn_h + image_gap;
            drew_on_page = true;
        }

        const bool has_text = text && *text;
        if (has_text) {
            if (drew_on_page && (writer.height - writer.margin - cursor_y) < writer.font_size * 4.0) {
                cairo_show_page(writer.context);
                check_cairo_status(writer.context);
                cursor_y = writer.margin;
            }
            render_text_from(writer, text, cursor_y);
            drew_on_page = true;
        }

        if (drew_on_page) {
            cairo_show_page(writer.context);
            check_cairo_status(writer.context);
        }
        return 0;
    } catch (const std::exception& exception) {
        set_error(error, exception.what());
        return -1;
    } catch (...) {
        set_error(error, "Unknown PDF composite page error");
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
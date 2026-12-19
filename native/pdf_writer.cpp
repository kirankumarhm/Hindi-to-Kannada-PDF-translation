#include <cairo-pdf.h>
#include <pango/pangocairo.h>

#include <algorithm>
#include <cmath>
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

struct StandaloneOverlayBox {
    int x;
    int y;
    int w;
    int h;
    int is_ellipse;
    int erase_only_ink;
    const char* text;
};

static void sample_bright_bg(
    cairo_surface_t* surf,
    int rx, int ry, int rw, int rh,
    unsigned char* out_r, unsigned char* out_g, unsigned char* out_b
) {
    const int w = cairo_image_surface_get_width(surf);
    const int h = cairo_image_surface_get_height(surf);
    const int stride = cairo_image_surface_get_stride(surf);
    unsigned char* data = cairo_image_surface_get_data(surf);

    double sr = 0.0, sg = 0.0, sb = 0.0;
    int count = 0;
    const int y_end = std::min(h, ry + rh);
    const int x_end = std::min(w, rx + rw);
    for (int y = std::max(0, ry); y < y_end; ++y) {
        unsigned char* row = data + y * stride;
        for (int x = std::max(0, rx); x < x_end; ++x) {
            const unsigned char b = row[x * 4 + 0];
            const unsigned char g = row[x * 4 + 1];
            const unsigned char r = row[x * 4 + 2];
            if ((r + g + b) / 3 > 205) {
                sr += r;
                sg += g;
                sb += b;
                ++count;
            }
        }
    }
    if (count > 0) {
        *out_r = static_cast<unsigned char>(sr / count);
        *out_g = static_cast<unsigned char>(sg / count);
        *out_b = static_cast<unsigned char>(sb / count);
    } else {
        *out_r = 255;
        *out_g = 255;
        *out_b = 255;
    }
}

static void erase_overlay_box(
    cairo_surface_t* surf,
    const StandaloneOverlayBox& box,
    unsigned char br, unsigned char bg, unsigned char bb
) {
    const int w = cairo_image_surface_get_width(surf);
    const int h = cairo_image_surface_get_height(surf);
    const int stride = cairo_image_surface_get_stride(surf);
    unsigned char* data = cairo_image_surface_get_data(surf);

    const double cx = box.x + box.w * 0.5;
    const double cy = box.y + box.h * 0.5;
    const double rx = std::max(1.0, box.w * 0.5);
    const double ry = std::max(1.0, box.h * 0.5);
    const int y_end = std::min(h, box.y + box.h);
    const int x_end = std::min(w, box.x + box.w);

    for (int y = std::max(0, box.y); y < y_end; ++y) {
        unsigned char* row = data + y * stride;
        for (int x = std::max(0, box.x); x < x_end; ++x) {
            if (box.is_ellipse) {
                const double dx = (x - cx) / rx;
                const double dy = (y - cy) / ry;
                if (dx * dx + dy * dy > 1.0) continue;
            }
            if (box.erase_only_ink) {
                const int b = row[x * 4 + 0];
                const int g = row[x * 4 + 1];
                const int r = row[x * 4 + 2];
                const int diff = std::abs(r - static_cast<int>(br))
                               + std::abs(g - static_cast<int>(bg))
                               + std::abs(b - static_cast<int>(bb));
                if (diff <= 35 && (r + g + b) / 3 >= 200) continue;
            }
            row[x * 4 + 0] = bb;
            row[x * 4 + 1] = bg;
            row[x * 4 + 2] = br;
        }
    }
    cairo_surface_mark_dirty(surf);
}

static void draw_overlay_text(cairo_t* cr, const StandaloneOverlayBox& box) {
    if (!box.text || !*box.text || box.w < 24 || box.h < 18) return;

    PangoFontMap* font_map = nullptr;
    PangoContext* pango_context = nullptr;
    PangoLayout* layout = nullptr;
    try {
        font_map = pango_cairo_font_map_new_for_font_type(CAIRO_FONT_TYPE_FT);
        if (font_map) {
            pango_context = pango_font_map_create_context(font_map);
            pango_cairo_update_context(cr, pango_context);
            layout = pango_layout_new(pango_context);
        } else {
            layout = pango_cairo_create_layout(cr);
        }
        if (!layout) throw std::runtime_error("Could not create Pango overlay layout");
        pango_cairo_context_set_resolution(pango_layout_get_context(layout), 72.0);

        const double pad_x = box.is_ellipse ? std::max(8.0, box.w * 0.08) : std::max(8.0, std::min(22.0, box.w * 0.03));
        const double pad_y = box.is_ellipse ? std::max(6.0, box.h * 0.08) : std::max(4.0, box.h * 0.08);
        const double avail_w = std::max(16.0, box.w - 2.0 * pad_x);
        const double avail_h = std::max(14.0, box.h - 2.0 * pad_y);

        pango_layout_set_width(layout, static_cast<int>(avail_w * PANGO_SCALE));
        pango_layout_set_wrap(layout, PANGO_WRAP_WORD);
        pango_layout_set_alignment(layout, PANGO_ALIGN_CENTER);
        pango_layout_set_text(layout, box.text, -1);

        const double max_font = std::min(22.0, std::max(10.0, avail_h * 0.38));
        const double min_font = 7.5;
        double chosen = min_font;
        int text_w = 0, text_h = 0;

        for (double sz = max_font; sz >= min_font; sz -= 0.5) {
            PangoFontDescription* desc = pango_font_description_new();
            pango_font_description_set_family(desc, "Noto Sans Kannada");
            pango_font_description_set_weight(desc, PANGO_WEIGHT_SEMIBOLD);
            pango_font_description_set_size(desc, static_cast<int>(sz * PANGO_SCALE));
            pango_layout_set_font_description(layout, desc);
            pango_layout_set_spacing(layout, static_cast<int>(sz * 0.25 * PANGO_SCALE));
            pango_layout_get_pixel_size(layout, &text_w, &text_h);
            pango_font_description_free(desc);
            if (text_w <= avail_w + 1.0 && text_h <= avail_h + 1.0) {
                chosen = sz;
                break;
            }
        }

        PangoFontDescription* desc = pango_font_description_new();
        pango_font_description_set_family(desc, "Noto Sans Kannada");
        pango_font_description_set_weight(desc, PANGO_WEIGHT_SEMIBOLD);
        pango_font_description_set_size(desc, static_cast<int>(chosen * PANGO_SCALE));
        pango_layout_set_font_description(layout, desc);
        pango_layout_set_spacing(layout, static_cast<int>(chosen * 0.25 * PANGO_SCALE));
        pango_layout_get_pixel_size(layout, &text_w, &text_h);
        pango_font_description_free(desc);

        const double draw_x = box.x + pad_x;
        double draw_y = box.y + pad_y + (avail_h - text_h) * 0.5;
        if (draw_y < box.y + 2.0) draw_y = box.y + 2.0;

        cairo_set_source_rgb(cr, 0.06, 0.06, 0.06);
        cairo_move_to(cr, draw_x, draw_y);
        pango_cairo_show_layout(cr, layout);

        g_object_unref(layout);
        if (pango_context) g_object_unref(pango_context);
        if (font_map) g_object_unref(font_map);
    } catch (...) {
        if (layout) g_object_unref(layout);
        if (pango_context) g_object_unref(pango_context);
        if (font_map) g_object_unref(font_map);
        throw;
    }
}

int standalone_pdf_add_comic_page(
    void* handle,
    const char* png_path,
    const StandaloneOverlayBox* boxes,
    int box_count,
    char** error
) {
    if (error) *error = nullptr;
    cairo_surface_t* canvas = nullptr;
    cairo_t* canvas_cr = nullptr;
    try {
        if (!handle || !png_path || !*png_path) {
            throw std::runtime_error("PDF writer or comic page image path is null");
        }
        auto& writer = *static_cast<StandalonePdfWriter*>(handle);
        if (writer.finished) throw std::runtime_error("PDF writer is finalized");

        CairoSurfaceGuard src;
        src.surface = cairo_image_surface_create_from_png(png_path);
        const auto status = cairo_surface_status(src.surface);
        if (status != CAIRO_STATUS_SUCCESS) {
            throw std::runtime_error(std::string("Could not load comic PNG: ") +
                                     cairo_status_to_string(status));
        }
        const int img_w = cairo_image_surface_get_width(src.surface);
        const int img_h = cairo_image_surface_get_height(src.surface);
        if (img_w <= 0 || img_h <= 0) {
            throw std::runtime_error("Comic PNG has invalid dimensions");
        }

        canvas = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, img_w, img_h);
        if (cairo_surface_status(canvas) != CAIRO_STATUS_SUCCESS) {
            throw std::runtime_error("Could not allocate comic canvas surface");
        }
        canvas_cr = cairo_create(canvas);
        cairo_set_source_surface(canvas_cr, src.surface, 0.0, 0.0);
        cairo_paint(canvas_cr);
        cairo_surface_flush(canvas);

        // Erase old text in all boxes first so neighboring overlays never clip each other.
        for (int i = 0; i < box_count; ++i) {
            if (!boxes) break;
            const auto& box = boxes[i];
            if (box.w <= 0 || box.h <= 0) continue;
            unsigned char br = 255, bg = 255, bb = 255;
            sample_bright_bg(canvas, box.x, box.y, box.w, box.h, &br, &bg, &bb);
            erase_overlay_box(canvas, box, br, bg, bb);
        }
        for (int i = 0; i < box_count; ++i) {
            if (!boxes) break;
            draw_overlay_text(canvas_cr, boxes[i]);
        }
        check_cairo_status(canvas_cr);
        cairo_surface_flush(canvas);

        // Fit the full comic artwork cleanly onto the PDF page (minimal/no text margins).
        const double sx = writer.width / static_cast<double>(img_w);
        const double sy = writer.height / static_cast<double>(img_h);
        const double scale = std::min(sx, sy);
        const double draw_w = img_w * scale;
        const double draw_h = img_h * scale;
        const double draw_x = (writer.width - draw_w) * 0.5;
        const double draw_y = (writer.height - draw_h) * 0.5;

        cairo_save(writer.context);
        cairo_translate(writer.context, draw_x, draw_y);
        cairo_scale(writer.context, scale, scale);
        cairo_set_source_surface(writer.context, canvas, 0.0, 0.0);
        cairo_paint(writer.context);
        cairo_restore(writer.context);
        cairo_show_page(writer.context);
        check_cairo_status(writer.context);

        cairo_destroy(canvas_cr);
        cairo_surface_destroy(canvas);
        return 0;
    } catch (const std::exception& exception) {
        if (canvas_cr) cairo_destroy(canvas_cr);
        if (canvas) cairo_surface_destroy(canvas);
        set_error(error, exception.what());
        return -1;
    } catch (...) {
        if (canvas_cr) cairo_destroy(canvas_cr);
        if (canvas) cairo_surface_destroy(canvas);
        set_error(error, "Unknown PDF comic page error");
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
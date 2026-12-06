/* Tid, kamera och serienummer ur RAW-filer via LibRaw, för format som kamadak-exif inte läser
   (RAF, CR3) och serienummer som bara finns i tillverkarens MakerNotes (Canon CR2, Fuji). */
#define LIBRAW_NODLL
#include <libraw/libraw.h>
#include <limits.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef struct {
    int has_time;
    int year, mon, day, hour, min, sec;
    char make[64], model[64], body_serial[64], internal_serial[64];
    float iso, aperture, shutter, focal;
    char lens[64];
} fu_raw_meta;

static void copy_str(char *dst, const char *src) {
    strncpy(dst, src, 63);
    dst[63] = 0;
}

/* 0 = ok, annars LibRaws felkod. */
int fu_raw_meta_read(const wchar_t *path, fu_raw_meta *out) {
    memset(out, 0, sizeof *out);
    libraw_data_t *d = libraw_init(0);
    if (!d) return -1;
    int r = libraw_open_wfile(d, path);
    if (r == 0) {
        time_t t = d->other.timestamp;
        struct tm tm;
        /* LibRaw gör om EXIF-tiden med mktime (lokal tid); localtime ger tillbaka kamerans väggklocka. */
        if (t > 0 && localtime_s(&tm, &t) == 0) {
            out->has_time = 1;
            out->year = tm.tm_year + 1900; out->mon = tm.tm_mon + 1; out->day = tm.tm_mday;
            out->hour = tm.tm_hour; out->min = tm.tm_min; out->sec = tm.tm_sec;
        }
        copy_str(out->make, d->idata.make);
        copy_str(out->model, d->idata.model);
        copy_str(out->body_serial, d->shootinginfo.BodySerial);
        copy_str(out->internal_serial, d->shootinginfo.InternalBodySerial);
        out->iso = d->other.iso_speed; out->aperture = d->other.aperture;
        out->shutter = d->other.shutter; out->focal = d->other.focal_len;
        copy_str(out->lens, d->lens.Lens);
    }
    libraw_close(d);
    return r;
}

int fu_jpeg_encode_rgb(const unsigned char *rgb, int w, int h, int quality, unsigned char **out, unsigned long *out_len);

/* LibRaw can report an 8-bit DNG thumbnail as RGB even when the strip has one byte per pixel. */
static int bitmap_channels(const libraw_processed_image_t *img, int mono_hint) {
    size_t pixels = (size_t)img->width * img->height;
    if (img->type != LIBRAW_IMAGE_BITMAP || img->bits != 8 || !pixels || pixels > INT_MAX / 3) return 0;
    if (img->colors == 3 && img->data_size == pixels * 3) return 3;
    if ((img->colors == 1 || mono_hint) && img->data_size == pixels) return 1;
    return 0;
}

static unsigned char *copy_rgb(const libraw_processed_image_t *img, int channels) {
    size_t pixels = (size_t)img->width * img->height;
    unsigned char *rgb = malloc(pixels * 3);
    if (!rgb) return NULL;
    if (channels == 3) {
        memcpy(rgb, img->data, pixels * 3);
    } else {
        for (size_t i = 0; i < pixels; i++) {
            rgb[3 * i] = rgb[3 * i + 1] = rgb[3 * i + 2] = img->data[i];
        }
    }
    return rgb;
}

/* Full RAW-avkodning till 8-bitars sRGB med kamerans vitbalans, rättvänd enligt flip (LibRaws minnesbild
   är redan roterad). För export och 100 % när kamerans inbäddade bild är för liten. Frigörs med fu_free. 0 = ok.
   flags: 1 = halv storlek, 2 = snabb (X-Trans med ett pass i stället för tre: cirka 3× snabbare). */
int fu_raw_decode_rgb(const wchar_t *path, int flags, unsigned char **rgb, int *w, int *h) {
    *rgb = NULL;
    libraw_data_t *d = libraw_init(0);
    if (!d) return -1;
    d->params.half_size = flags & 1; /* 2×2-block blir en pixel: ingen demosaicing, flera gånger snabbare */
    d->params.use_camera_wb = 1;
    d->params.output_bps = 8;
    d->params.output_color = 1; /* sRGB */
    int r = libraw_open_wfile(d, path);
    if (r == 0) r = libraw_unpack(d);
    if (r == 0 && (flags & 2) && d->idata.filters == 9) d->params.user_qual = 2; /* LibRaw: X-Trans + kvalitet 2 = ett pass */
    if (r == 0) r = libraw_dcraw_process(d);
    if (r == 0) {
        int e = 0;
        libraw_processed_image_t *img = libraw_dcraw_make_mem_image(d, &e);
        int channels = img ? bitmap_channels(img, 0) : 0;
        if (!img) {
            r = e ? e : -1;
        } else if (channels) {
            *rgb = copy_rgb(img, channels);
            if (*rgb) {
                *w = img->width;
                *h = img->height;
            } else {
                r = -2;
            }
        } else {
            r = -4;
        }
        if (img) libraw_dcraw_clear_mem(img);
    }
    libraw_close(d);
    return r;
}

/* Kamerans inbäddade förhandsvisning som JPEG (bitmap-miniatyrer kodas om). *orientation får EXIF-värde
   ur LibRaws flip (0 → 1, 3 → 3, 5 → 8, 6 → 6). Bufferten frigörs med fu_free. 0 = ok. */
/* *sensor_long: bildens långsida i pixlar enligt LibRaw (efter beskärning av maskade kanter), 0 om okänd. */
int fu_raw_thumb(const wchar_t *path, unsigned char **out, unsigned long *out_len, int *orientation, int *sensor_long, int *mono_dng) {
    *out = NULL;
    *out_len = 0;
    *orientation = 1;
    *sensor_long = 0;
    *mono_dng = 0;
    libraw_data_t *d = libraw_init(0);
    if (!d) return -1;
    int r = libraw_open_wfile(d, path);
    if (r == 0) {
        *sensor_long = d->sizes.width > d->sizes.height ? d->sizes.width : d->sizes.height;
        *mono_dng = d->idata.dng_version && d->idata.colors == 1 && d->idata.filters == 0;
    }
    if (r == 0) r = libraw_unpack_thumb(d);
    if (r == 0) {
        int f = d->sizes.flip;
        *orientation = f == 3 ? 3 : f == 5 ? 8 : f == 6 ? 6 : 1;
        int e = 0;
        libraw_processed_image_t *t = libraw_dcraw_make_mem_thumb(d, &e);
        int channels = t ? bitmap_channels(t, *mono_dng) : 0;
        if (!t) {
            r = e ? e : -1;
        } else if (t->type == LIBRAW_IMAGE_JPEG) {
            *out = malloc(t->data_size);
            if (*out) {
                memcpy(*out, t->data, t->data_size);
                *out_len = t->data_size;
            } else {
                r = -2;
            }
        } else if (channels == 3) {
            r = fu_jpeg_encode_rgb(t->data, t->width, t->height, 90, out, out_len);
        } else if (channels == 1) {
            unsigned char *rgb = copy_rgb(t, channels);
            r = rgb ? fu_jpeg_encode_rgb(rgb, t->width, t->height, 90, out, out_len) : -2;
            free(rgb);
        } else {
            r = -4;
        }
        if (t) libraw_dcraw_clear_mem(t);
    }
    libraw_close(d);
    return r;
}

/* Den största förhandsvisningen när den är JPEG XL (Adobes förlustiga DNG, DNG 1.7): LibRaw ger då filens bytes oavkodade.
   Bufferten frigörs med fu_free. 0 = ok, -10 = förhandsvisningen är inte JPEG XL. */
int fu_raw_jxl_preview(const wchar_t *path, unsigned char **out, unsigned long *out_len) {
    *out = NULL;
    *out_len = 0;
    libraw_data_t *d = libraw_init(0);
    if (!d) return -1;
    d->rawparams.options |= LIBRAW_RAWOPTIONS_ALLOW_JPEGXL_PREVIEWS;
    int r = libraw_open_wfile(d, path);
    if (r == 0) r = libraw_unpack_thumb(d);
    if (r == 0) {
        if (d->thumbnail.tformat == LIBRAW_THUMBNAIL_JPEGXL && d->thumbnail.thumb && d->thumbnail.tlength > 0) {
            *out = malloc(d->thumbnail.tlength);
            if (*out) {
                memcpy(*out, d->thumbnail.thumb, d->thumbnail.tlength);
                *out_len = d->thumbnail.tlength;
            } else {
                r = -2;
            }
        } else {
            r = -10;
        }
    }
    libraw_close(d);
    return r;
}
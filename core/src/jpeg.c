/* Förhandsvisningar med libjpeg-turbo: avkoda i minsta DCT-skala som fortfarande är minst så stor som
   målet (1/2, 1/4, 1/8 är 3–6 gånger snabbare än full avkodning), skala resten bilinjärt, rotera enligt
   EXIF-orientering och koda som JPEG. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <setjmp.h>
#include <jpeglib.h>
#include <lcms2.h>

struct fu_err {
    struct jpeg_error_mgr pub;
    jmp_buf jb;
};
static void on_error(j_common_ptr c) { longjmp(((struct fu_err *)c->err)->jb, 1); }

void fu_free(void *p) { free(p); }

static void convert_to_srgb(struct jpeg_decompress_struct *d, unsigned char *pixels, int w, int h) {
    unsigned char *icc = NULL;
    unsigned int len = 0;
    if (!jpeg_read_icc_profile(d, &icc, &len)) return;
    cmsHPROFILE input = cmsOpenProfileFromMem(icc, len);
    cmsHPROFILE output = cmsCreate_sRGBProfile();
    if (input && output && cmsGetColorSpace(input) == cmsSigRgbData) {
        cmsHTRANSFORM transform = cmsCreateTransform(input, TYPE_RGB_8, output, TYPE_RGB_8, INTENT_PERCEPTUAL, 0);
        if (transform) {
            cmsDoTransform(transform, pixels, pixels, (cmsUInt32Number)w * h);
            cmsDeleteTransform(transform);
        }
    }
    if (input) cmsCloseProfile(input);
    if (output) cmsCloseProfile(output);
    free(icc);
}

static unsigned char *decode_scaled(const unsigned char *in, unsigned long len, int max_edge, int srgb, int *w, int *h) {
    struct jpeg_decompress_struct d;
    struct fu_err e;
    unsigned char *volatile buf = NULL;
    d.err = jpeg_std_error(&e.pub);
    e.pub.error_exit = on_error;
    if (setjmp(e.jb)) {
        jpeg_destroy_decompress(&d);
        free(buf);
        return NULL;
    }
    jpeg_create_decompress(&d);
    jpeg_mem_src(&d, in, len);
    if (srgb) jpeg_save_markers(&d, JPEG_APP0 + 2, 0xffff);
    jpeg_read_header(&d, TRUE);
    if (srgb && (size_t)d.image_width * d.image_height > 100000000) longjmp(e.jb, 1);
    unsigned long long_edge = d.image_width > d.image_height ? d.image_width : d.image_height;
    unsigned denom = 1;
    while (max_edge > 0 && denom < 8 && long_edge / (denom * 2) >= (unsigned long)max_edge) denom *= 2;
    d.scale_num = 1;
    d.scale_denom = denom;
    d.out_color_space = JCS_RGB;
    jpeg_start_decompress(&d);
    *w = (int)d.output_width;
    *h = (int)d.output_height;
    buf = malloc((size_t)*w * (size_t)*h * 3);
    if (!buf) longjmp(e.jb, 1);
    while (d.output_scanline < d.output_height) {
        unsigned char *row = buf + (size_t)d.output_scanline * (size_t)*w * 3;
        jpeg_read_scanlines(&d, &row, 1);
    }
    if (srgb) convert_to_srgb(&d, buf, *w, *h);
    jpeg_finish_decompress(&d);
    jpeg_destroy_decompress(&d);
    return buf;
}

/* Full avkodning till RGB8 (för tester och senare skärpeanalys). Frigörs med fu_free. */
unsigned char *fu_jpeg_decode_rgb(const unsigned char *in, unsigned long len, int *w, int *h) {
    return decode_scaled(in, len, 0, 0, w, h);
}

/* Bilinjär nedskalning; används bara för faktorer under 2 efter DCT-skalningen. */
static unsigned char *resize(const unsigned char *src, int w, int h, int nw, int nh) {
    unsigned char *dst = malloc((size_t)nw * nh * 3);
    if (!dst) return NULL;
    for (int y = 0; y < nh; y++) {
        double fy = (y + 0.5) * h / nh - 0.5;
        int y0 = fy < 0 ? 0 : (int)fy, y1 = y0 + 1 < h ? y0 + 1 : h - 1;
        double ty = fy - y0 < 0 ? 0 : fy - y0;
        for (int x = 0; x < nw; x++) {
            double fx = (x + 0.5) * w / nw - 0.5;
            int x0 = fx < 0 ? 0 : (int)fx, x1 = x0 + 1 < w ? x0 + 1 : w - 1;
            double tx = fx - x0 < 0 ? 0 : fx - x0;
            for (int c = 0; c < 3; c++) {
                double a = src[((size_t)y0 * w + x0) * 3 + c], b = src[((size_t)y0 * w + x1) * 3 + c];
                double cc = src[((size_t)y1 * w + x0) * 3 + c], d = src[((size_t)y1 * w + x1) * 3 + c];
                double v = (a * (1 - tx) + b * tx) * (1 - ty) + (cc * (1 - tx) + d * tx) * ty;
                dst[((size_t)y * nw + x) * 3 + c] = (unsigned char)(v + 0.5);
            }
        }
    }
    return dst;
}

/* Halverar med 2×2-medelvärde. Bilinjär skalning ensam ger vikning (aliasing) vid stora faktorer,
   så stora RGB-bilder (RAW-avkodning) halveras först tills det återstår mindre än faktor 2. */
static unsigned char *halve(const unsigned char *src, int w, int h, int *nw, int *nh) {
    *nw = w / 2;
    *nh = h / 2;
    unsigned char *dst = malloc((size_t)*nw * *nh * 3);
    if (!dst) return NULL;
    for (int y = 0; y < *nh; y++)
        for (int x = 0; x < *nw; x++)
            for (int c = 0; c < 3; c++) {
                const unsigned char *p = src + ((size_t)(2 * y) * w + 2 * x) * 3 + c;
                dst[((size_t)y * *nw + x) * 3 + c] = (unsigned char)((p[0] + p[3] + p[(size_t)w * 3] + p[(size_t)w * 3 + 3] + 2) / 4);
            }
    return dst;
}

/* EXIF-orientering, inklusive speglade varianter. */
static unsigned char *rotate(const unsigned char *src, int w, int h, int orientation, int *nw, int *nh) {
    if (orientation < 2 || orientation > 8) {
        *nw = w;
        *nh = h;
        return NULL;
    }
    *nw = orientation < 5 ? w : h;
    *nh = orientation < 5 ? h : w;
    unsigned char *dst = malloc((size_t)w * h * 3);
    if (!dst) return NULL;
    for (int y = 0; y < h; y++)
        for (int x = 0; x < w; x++) {
            int dx, dy;
            switch (orientation) {
                case 2: dx = w - 1 - x; dy = y; break;
                case 3: dx = w - 1 - x; dy = h - 1 - y; break;
                case 4: dx = x; dy = h - 1 - y; break;
                case 5: dx = y; dy = x; break;
                case 6: dx = h - 1 - y; dy = x; break;
                case 7: dx = h - 1 - y; dy = w - 1 - x; break;
                default: dx = y; dy = w - 1 - x; break;
            }
            memcpy(dst + ((size_t)dy * *nw + dx) * 3, src + ((size_t)y * w + x) * 3, 3);
        }
    return dst;
}

unsigned char *fu_jpeg_decode_social_rgb(const unsigned char *in, unsigned long len, int orientation, int *w, int *h) {
    unsigned char *img = decode_scaled(in, len, 0, 1, w, h);
    if (!img || orientation < 2 || orientation > 8) return img;
    unsigned char *rotated = rotate(img, *w, *h, orientation, w, h);
    free(img);
    return rotated;
}

unsigned char *fu_resize_social_rgb(const unsigned char *src, int w, int h, int nw, int nh) {
    return resize(src, w, h, nw, nh);
}

int fu_jpeg_encode_rgb(const unsigned char *rgb, int w, int h, int quality, unsigned char **out, unsigned long *out_len) {
    struct jpeg_compress_struct c;
    struct fu_err e;
    *out = NULL;
    *out_len = 0;
    c.err = jpeg_std_error(&e.pub);
    e.pub.error_exit = on_error;
    if (setjmp(e.jb)) {
        jpeg_destroy_compress(&c);
        free(*out);
        *out = NULL;
        return -1;
    }
    jpeg_create_compress(&c);
    jpeg_mem_dest(&c, out, out_len);
    c.image_width = (JDIMENSION)w;
    c.image_height = (JDIMENSION)h;
    c.input_components = 3;
    c.in_color_space = JCS_RGB;
    jpeg_set_defaults(&c);
    jpeg_set_quality(&c, quality, TRUE);
    jpeg_start_compress(&c, TRUE);
    while (c.next_scanline < c.image_height) {
        JSAMPROW row = (JSAMPROW)(rgb + (size_t)c.next_scanline * w * 3);
        jpeg_write_scanlines(&c, &row, 1);
    }
    jpeg_finish_compress(&c);
    jpeg_destroy_compress(&c);
    return 0;
}

/* max_edge <= 0: full storlek. 0 = ok, -1 = kunde inte avkoda, -2 = slut på minne, -3 = kunde inte koda. */
int fu_jpeg_preview(const unsigned char *in, unsigned long len, int max_edge, int orientation, int quality,
                    unsigned char **out, unsigned long *out_len, int *out_w, int *out_h) {
    int w, h;
    unsigned char *img = decode_scaled(in, len, max_edge, 0, &w, &h);
    if (!img) return -1;
    int long_edge = w > h ? w : h;
    if (max_edge > 0 && long_edge > max_edge) {
        int nw = (int)((double)w * max_edge / long_edge + 0.5), nh = (int)((double)h * max_edge / long_edge + 0.5);
        unsigned char *r = resize(img, w, h, nw < 1 ? 1 : nw, nh < 1 ? 1 : nh);
        free(img);
        if (!r) return -2;
        img = r;
        w = nw < 1 ? 1 : nw;
        h = nh < 1 ? 1 : nh;
    }
    int rw, rh;
    unsigned char *rot = rotate(img, w, h, orientation, &rw, &rh);
    if (orientation >= 2 && orientation <= 8) {
        free(img);
        if (!rot) return -2;
        img = rot;
    }
    *out_w = rw;
    *out_h = rh;
    int r = fu_jpeg_encode_rgb(img, rw, rh, quality, out, out_len);
    free(img);
    return r == 0 ? 0 : -3;
}

/* RGB8 (redan rättvänd) → JPEG med långsidan högst max_edge (<= 0: full storlek). Tar över ägandet av rgb. */
int fu_rgb_to_jpeg(unsigned char *rgb, int w, int h, int max_edge, int quality,
                   unsigned char **out, unsigned long *out_len, int *out_w, int *out_h) {
    while (max_edge > 0 && (w > h ? w : h) >= 2 * max_edge) {
        int nw, nh;
        unsigned char *r = halve(rgb, w, h, &nw, &nh);
        free(rgb);
        if (!r) return -2;
        rgb = r;
        w = nw;
        h = nh;
    }
    int long_edge = w > h ? w : h;
    if (max_edge > 0 && long_edge > max_edge) {
        int nw = (int)((double)w * max_edge / long_edge + 0.5), nh = (int)((double)h * max_edge / long_edge + 0.5);
        unsigned char *r = resize(rgb, w, h, nw < 1 ? 1 : nw, nh < 1 ? 1 : nh);
        free(rgb);
        if (!r) return -2;
        rgb = r;
        w = nw < 1 ? 1 : nw;
        h = nh < 1 ? 1 : nh;
    }
    *out_w = w;
    *out_h = h;
    int r = fu_jpeg_encode_rgb(rgb, w, h, quality, out, out_len);
    free(rgb);
    return r == 0 ? 0 : -3;
}

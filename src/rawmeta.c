/* Tid, kamera och serienummer ur RAW-filer via LibRaw, för format som kamadak-exif inte läser
   (RAF, CR3) och serienummer som bara finns i tillverkarens MakerNotes (Canon CR2, Fuji). */
#define LIBRAW_NODLL
#include <libraw/libraw.h>
#include <string.h>
#include <time.h>

typedef struct {
    int has_time;
    int year, mon, day, hour, min, sec;
    char make[64], model[64], body_serial[64], internal_serial[64];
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
    }
    libraw_close(d);
    return r;
}

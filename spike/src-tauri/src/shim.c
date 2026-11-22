/* Fält i LibRaw som C-API:t saknar setter för. */
#define LIBRAW_NODLL
#include <libraw/libraw.h>

/* Avkoda bara ett område: vänster, topp, bredd, höjd i sensorpixlar. */
void fu_set_cropbox(libraw_data_t *d, unsigned x, unsigned y, unsigned w, unsigned h)
{
    d->params.cropbox[0] = x;
    d->params.cropbox[1] = y;
    d->params.cropbox[2] = w;
    d->params.cropbox[3] = h;
}

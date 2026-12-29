#ifndef ISO_CONTROL_BRIDGE_H
#define ISO_CONTROL_BRIDGE_H
#include "wire.h"
#include <stdint.h>

/* Platform supplies closed, bounded records in the GEMDRIVE directory.
   write returns one on success, zero on failure or minus one if locked, read returns the number of bytes or a negative error. */
int iso_write_request(const char *record, unsigned size);
int iso_read_reply(char *record, unsigned capacity);

int iso_read_frame(const char *id,unsigned block,unsigned char data[ISO_FRAME_CHUNK]);

/* Call once per complete USB line. Zero means the guest reply is still pending. */
int iso_bridge_pending(uint32_t now);
void iso_bridge_guest_reset(void);
int iso_bridge_line(const char *line,unsigned n,uint32_t now,char reply[ISO_REPLY_CAP]);
#endif

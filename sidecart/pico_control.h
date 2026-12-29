#ifndef ISO_PICO_CONTROL_H
#define ISO_PICO_CONTROL_H
#include <stdbool.h>
#include <stdint.h>
void iso_control_drive_call(uint16_t command);
void iso_control_guest_reset(void);
bool iso_control_prepare(const char *root);
bool iso_control_idle_path(const char *path);
bool iso_control_runtime(void);
void iso_control_start(void);
void iso_control_tick(void);
#endif

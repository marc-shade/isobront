/* Linux host for the firmware code that works on the card: the mailbox, the
   key file and the guard over the key. test_card.py builds and runs it. The
   working folder stands for the card. On 29 December 2026 the same firmware
   code gave the same answers with the real ff.c R0.15 on a card image. That run
   is not part of the tests, so a new use of FatFs needs a new look there. */
#include "wifi_control.c"
#include "pico_control.h"
#include <errno.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <unistd.h>

static const char *host(const char *path) {
    if (!strncmp(path, "0:", 2)) path += 2;
    path += strspn(path, "/");
    return *path ? path : ".";
}

/* FatFs tells a missing file from a missing folder on the way to it. */
static FRESULT missing(const char *path) {
    char folder[200];
    struct stat st;
    snprintf(folder, sizeof folder, "%s", path);
    char *slash = strrchr(folder, '/');
    if (!slash) return FR_NO_FILE;
    *slash = 0;
    return !stat(folder, &st) && S_ISDIR(st.st_mode) ? FR_NO_FILE : FR_NO_PATH;
}

FRESULT f_open(FIL *f, const char *path, unsigned char mode) {
    struct stat st;
    path = host(path);
    bool found = !stat(path, &st);
    if (!found && errno != ENOENT) return FR_DISK_ERR;
    if (found && S_ISDIR(st.st_mode)) return mode & FA_WRITE ? FR_DENIED : FR_NO_FILE;
    if (!found && !(mode & FA_CREATE_ALWAYS)) return missing(path);
    f->file = fopen(path, mode & FA_WRITE ? "wb" : "rb");
    /* A file without read permission stands for a card that fails. */
    return f->file ? FR_OK : mode & FA_WRITE ? FR_DENIED : FR_DISK_ERR;
}
FRESULT f_close(FIL *f) { return fclose(f->file) ? FR_DISK_ERR : FR_OK; }
FRESULT f_read(FIL *f, void *data, UINT n, UINT *got) {
    *got = (UINT)fread(data, 1, n, f->file);
    return ferror(f->file) ? FR_DISK_ERR : FR_OK;
}
FRESULT f_write(FIL *f, const void *data, UINT n, UINT *put) {
    *put = (UINT)fwrite(data, 1, n, f->file);
    return *put == n ? FR_OK : FR_DISK_ERR;
}
FSIZE_t f_size(FIL *f) {
    struct stat st;
    return fstat(fileno(f->file), &st) ? 0 : (FSIZE_t)st.st_size;
}
FRESULT f_mkdir(const char *path) {
    path = host(path);
    if (!mkdir(path, 0700)) return FR_OK;
    return errno == EEXIST ? FR_EXIST : errno == ENOENT ? FR_NO_PATH : FR_DENIED;
}
FRESULT f_unlink(const char *path) {
    struct stat st;
    path = host(path);
    if (stat(path, &st)) return missing(path);
    /* On FAT the file itself carries the write protection, not its folder. */
    if (!(st.st_mode & S_IWUSR)) return FR_DENIED;
    return remove(path) ? FR_DENIED : FR_OK; /* An empty folder goes too. */
}
FRESULT f_chmod(const char *path, unsigned char attributes, unsigned char mask) {
    struct stat st;
    path = host(path);
    if (stat(path, &st)) return missing(path);
    if (mask & AM_RDO && chmod(path, attributes & AM_RDO ? st.st_mode & ~0222u : st.st_mode | S_IWUSR))
        return FR_DISK_ERR;
    return FR_OK;
}

SettingsConfigEntry *settings_find_entry(void *context, const char *name) {
    static SettingsConfigEntry station = {"1"};
    (void)context;
    return strcmp(name, PARAM_WIFI_MODE) ? NULL : &station;
}
void *gconfig_getContext(void) { return NULL; }
void mbedtls_platform_zeroize(void *data, size_t n) { memset(data, 0, n); }

/* start ROOT: the start of the firmware, then the ready flag and the key.
   guard ROOT PATH...: one digit for each path, 1 when the guest may use it. */
int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "start")) {
        printf("%d ", iso_control_prepare(argv[2]));
        for (unsigned i = 0; has_key && i < sizeof key; ++i) printf("%02x", key[i]);
        puts(has_key ? "" : "none");
        return 0;
    }
    if (argc < 4 || strcmp(argv[1], "guard")) return 2;
    for (int i = 3; i < argc; ++i) putchar('0' + wifi_guest_path_allowed(argv[2], argv[i]));
    putchar('\n');
    return 0;
}

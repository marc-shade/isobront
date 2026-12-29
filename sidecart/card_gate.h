/* Declarations for card_gate.c, in place of the FatFs, Pico SDK, lwIP and
   mbedTLS headers of the firmware. test_card.py makes every one of those
   headers a file that includes this one. */
#ifndef ISO_CARD_GATE_H
#define ISO_CARD_GATE_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

/* FatFs, over a Linux folder that stands for the card. */
typedef unsigned UINT;
typedef unsigned long FSIZE_t;
typedef struct { FILE *file; } FIL;
typedef enum { FR_OK, FR_DISK_ERR, FR_NO_FILE, FR_NO_PATH, FR_DENIED, FR_EXIST, FR_LOCKED } FRESULT;
enum { FA_READ = 1, FA_WRITE = 2, FA_CREATE_ALWAYS = 8, AM_RDO = 1 };
FRESULT f_open(FIL *, const char *, unsigned char), f_close(FIL *);
FRESULT f_read(FIL *, void *, UINT, UINT *), f_write(FIL *, const void *, UINT, UINT *);
FRESULT f_lseek(FIL *, FSIZE_t), f_mkdir(const char *), f_unlink(const char *);
FRESULT f_chmod(const char *, unsigned char attributes, unsigned char mask);
FSIZE_t f_size(FIL *);

/* The rest is never called here. The linker drops the code that names it. */
typedef uint8_t u8_t;
typedef uint16_t u16_t;
typedef int err_t;
typedef struct { uint32_t addr; } ip4_addr_t;
typedef ip4_addr_t ip_addr_t;
struct netif { ip4_addr_t ip, mask; };
struct pbuf { u16_t tot_len; };
struct tcp_pcb { ip_addr_t local_ip; };
extern struct cyw43 { struct netif netif[1]; } cyw43_state;
typedef struct { const char *value; } SettingsConfigEntry;
enum { ERR_OK = 0, ERR_MEM = -1, ERR_ABRT = -13, TCP_WRITE_FLAG_COPY = 1, IPADDR_TYPE_V4 = 0 };
enum { CYW43_ITF_STA = 0, WIFI_MODE_STA = 1, NETWORK_WIFI_STA_CONN_OK = 0, BOARD_TUD_RHPORT = 0 };
enum { MBEDTLS_ERR_SSL_WANT_READ = -1, MBEDTLS_ERR_SSL_WANT_WRITE = -2, MBEDTLS_ERR_SSL_INTERNAL_ERROR = -3 };
#define PARAM_WIFI_MODE "WIFI_MODE"
SettingsConfigEntry *settings_find_entry(void *, const char *);
void *gconfig_getContext(void);
void mbedtls_platform_zeroize(void *, size_t);
uint64_t get_absolute_time(void);
uint32_t to_ms_since_boot(uint64_t);
void sleep_ms(uint32_t);
const ip4_addr_t *netif_ip4_addr(struct netif *), *netif_ip4_netmask(struct netif *);
const ip_addr_t *netif_ip_addr4(struct netif *);
bool netif_is_up(struct netif *), netif_is_link_up(struct netif *);
int ip4_addr1(const ip4_addr_t *), ip4_addr_isloopback(const ip4_addr_t *);
int ip4_addr_isbroadcast(const ip4_addr_t *, struct netif *), ip_addr_eq(const ip_addr_t *, const ip_addr_t *);
void cyw43_arch_disable_sta_mode(void);
void network_safePoll(void);
int network_wifiInit(int), network_wifiStaConnectStart(void);
bool rtc_ntpBegin(void), rtc_ntpPoll(bool);
void pbuf_free(struct pbuf *);
u16_t pbuf_copy_partial(struct pbuf *, void *, u16_t, u16_t);
struct tcp_pcb *tcp_new_ip_type(int), *tcp_listen_with_backlog(struct tcp_pcb *, u8_t);
void tcp_bind_netif(struct tcp_pcb *, struct netif *), tcp_abort(struct tcp_pcb *);
err_t tcp_bind(struct tcp_pcb *, const ip_addr_t *, u16_t), tcp_close(struct tcp_pcb *);
void tcp_nagle_disable(struct tcp_pcb *), tcp_recved(struct tcp_pcb *, u16_t);
void tcp_err(struct tcp_pcb *, void (*)(void *, err_t));
void tcp_accept(struct tcp_pcb *, err_t (*)(void *, struct tcp_pcb *, err_t));
void tcp_recv(struct tcp_pcb *, err_t (*)(void *, struct tcp_pcb *, struct pbuf *, err_t));
u16_t tcp_sndbuf(struct tcp_pcb *);
err_t tcp_write(struct tcp_pcb *, const void *, u16_t, u8_t), tcp_output(struct tcp_pcb *);
bool tud_inited(void), tud_init(int), tud_deinit(int), tud_connect(void), tud_disconnect(void);
bool tud_cdc_connected(void);
void tud_task_ext(uint32_t, bool);
uint32_t tud_cdc_write(const void *, uint32_t), tud_cdc_write_flush(void), tud_cdc_available(void);
int32_t tud_cdc_read_char(void);
#endif

// A patch for the firmware of the Hantek 2xx2, application of September 2021
// (HantekHTX2021090901.dfu). See README.md for what was found in the firmware
// and for how this gets into it.
//
// It is linked to the blank flash behind the application and reached from
// ten places of the stock code, which patch.py changes. Everything that is
// called or read here is the stock firmware's, at the addresses below: they
// fit this one firmware and no other.

#include <stdint.h>

typedef uint8_t u8;
typedef uint16_t u16;
typedef uint32_t u32;

// What the device answers to PATCH_INFO.
#define PATCH_VERSION 2
#define PATCH_FEATURE_STREAM 0x01 // capture read in one go
#define PATCH_FEATURE_MEMORY 0x02 // memory read that arrives
#define PATCH_FEATURE_RESTART 0x04 // timing of the restart can be set
#define PATCH_FEATURE_REREAD 0x08 // what the FPGA did not answer is read again
#define PATCH_FEATURE_BANNER 0x10 // the screen says so while in remote control
#define PATCH_INFO_CMD 0x50

// --------------------------------------------------------------- the firmware

// Thumb code: the lowest bit of the address has to be set to call it.
#define FW(address, type) ((type)((address) | 1))

// Copies TX_LEN bytes of TX to endpoint 1 and lets the endpoint send them. It
// does not wait for anything: what was there and not yet sent is gone.
#define usb_send FW(0x080342e0, void (*)(void))
// SetEPTxStatus() of ST's USB library.
#define usb_set_tx_status FW(0x08036f94, void (*)(u8 endpoint, u16 status))
#define EP_TX_NAK 0x20

// Has the samples around the centre of the screen put to CAPTURE. -1 if
// there is no capture to take them from.
#define capture_fetch FW(0x0801115e, int (*)(u16 total, u16 position, u16 length, u8 *reply))
// Waits until the capture is done, then has all of the sample memory put to
// MEMORY, MEMORY_CHANNEL bytes apart for the two channels.
#define memory_fetch FW(0x08011270, void (*)(void))
// How many channels are on, and whether the given one is: 1 if so.
#define channels_on FW(0x0800eafa, u8 (*)(void))
#define channel_on FW(0x0800eae8, u8 (*)(u8 channel))
// What the stock capture read calls before it takes the samples, if
// SCOPE_STATE[2] is 1, and after it has sent the last of them: the second one
// with 1 is what starts the scope again.
#define scope_set_state FW(0x080131e6, void (*)(u8 state))
#define scope_run FW(0x08013210, void (*)(u8 run))

// The command as it came from endpoint 2, and the reply to it.
#define CMD ((const u8 *)0x2000c8b4)
#define TX ((u8 *)0x2000c8f4)
#define TX_LEN (*(volatile u16 *)0x2000cc8e)
// Set to 0xff by the interrupt when the host has taken a packet from endpoint
// 1. The stock firmware never looks at it.
#define TX_DONE (*(volatile u8 *)0x2000cd04)

#define SCOPE_STATE ((const volatile u8 *)0x2000cb8c)
#define CAPTURE ((const u8 *)0x20005044)
// What CAPTURE holds: the next variable of the firmware is this far behind
// it. The stock code fetches as many samples as are asked for.
#define CAPTURE_SIZE 0x1800
// Where in CAPTURE the stock capture read is, which hands out one packet for
// each request.
#define CAPTURE_POSITION (*(volatile u16 *)0x2000cc94)

#define MEMORY ((const u8 *)0x20002044)
#define MEMORY_CHANNEL 0x1800
// Samples of a channel in the memory, 3072 or 6144, by MEMORY_DEPTH_INDEX.
#define MEMORY_DEPTHS ((const u16 *)0x20001b70)
#define MEMORY_DEPTH_INDEX (*(const volatile int16_t *)(0x2000ca4c + 12))

// The stock code that sets the control byte of a channel's input stage: it
// writes the byte, waits 50 ms, writes it without the bits of INPUT_COILS and
// waits 50 ms again, then remembers the byte in INPUT_LAST_1 or _2. The two
// bits are the coils of the relay of the attenuator: bit 0 is set for the
// scales up to 200 mV, bit 3 for those from 500 mV. Bit 4 is DC coupling, bit
// 2 the bandwidth limit, the bits from 5 on choose the gain, and bit 1 is
// set while the channel is off.
#define input_set_1 FW(0x0801e20e, void (*)(u8 value))
#define input_set_2 FW(0x0801e274, void (*)(u8 value))
#define INPUT_LAST_1 (*(const volatile u8 *)0x2000ccdf)
#define INPUT_LAST_2 (*(const volatile u8 *)0x2000cce0)
#define INPUT_COILS 0x09
#define INPUT_CHANNEL_OFF 0x02
#define INPUT_PULSE_STOCK 50
#define INPUT_SETTLE_STOCK 50
// The byte goes to register 0xa8 of the channel, over SPI, with pin 4 of
// port A low for as long as it takes.
#define REGISTER_INPUT 0xa8
#define spi_write FW(0x0801cb16, void (*)(const u8 *data, u16 len))
#define gpio_set FW(0x0801806c, void (*)(u32 port, u16 pins))
#define gpio_reset FW(0x08018072, void (*)(u32 port, u16 pins))
#define GPIOA 0x40010800
#define SPI_SELECT 0x10
// Waits, by the SysTick timer.
#define delay_ms FW(0x0800c730, void (*)(u16 ms))

// The patch's own memory. The firmware's variables end at 0x2000cd30, its
// stack is the 8 KB above them and its heap the 1 KB above that, up to
// 0x2000f130. The rest of the 64 KB nothing in the firmware names. Nothing
// sets it at start either, hence the mark and the check.
#define CONFIG ((volatile u8 *)0x2000ff00)
#define CONFIG_MARK_0 0xa5
#define CONFIG_MARK_1 0x5a
#define CONFIG_PULSE 2
#define CONFIG_SETTLE 3
#define CONFIG_FLAGS 4
#define CONFIG_CHECK 5
#define RESTART_SKIP_OFF 0x01 // no pulse for a channel that is off
#define RESTART_CMD 0x51
#define RESTART_SET 0x5a

// What the FPGA tells of a capture, each read over SPI into variables of the
// firmware: its status, where bit 1 says that there is a capture, and the
// address in its memory at which that capture ends, 0 to CAPTURE_END_MOST.
#define fpga_read_status FW(0x0801e6a4, void (*)(u8 unused))
#define fpga_read_end FW(0x0801e748, void (*)(void))
#define FPGA_STATUS (*(volatile u8 *)0x2000ccfb)
#define FPGA_STATUS_CAPTURED 0x02
#define FPGA_END_LOW (*(const volatile u8 *)0x2000ccfe)
#define FPGA_END_HIGH (*(const volatile u8 *)0x2000ccff)
#define CAPTURE_END_MOST 3072
// Reads samples of the capture from the FPGA, from an address on, makes
// them what is sent and puts them into CAPTURE.
#define fpga_read_capture \
    FW(0x0801cdc4, void (*)(u16 length, u8 address_low, u8 address_high, u8 channels, u8 channel))
// Asked for something, the FPGA does not answer at all once in two hundred
// times, whatever it is asked and however much time it is given: all that
// is read then is 0xff. Asked again it answers. This many times it is asked
// for the end address.
#define FPGA_TRIES 3

// What happened to captures since the device was turned on, for whoever
// wants to know: behind the timing in the patch's memory, with a mark of
// its own.
#define DROPS ((volatile u16 *)0x2000ff10)
#define DROPS_MARK 0x3c5a
#define DROPS_BAD_READS 1 // end addresses read that were out of range
#define DROPS_DROPPED 2   // captures dropped for it
#define DROPS_LAST_END 3  // the last such address
#define DROPS_REREAD 4    // captures whose samples came out other when read again
#define DROPS_VALUES 4
#define DROPS_CMD 0x52

// Remote control, device setting command REMOTE_CMD with 1 or 0. While
// REMOTE is 1 the main loop, 0x080364ec, goes round at its top, 0x080368a6
// to 0x080368f4: it queues the keys and runs the commands from USB, and
// never gets to what draws the screen. So what is drawn when REMOTE is set
// stays for as long as it is.
#define REMOTE (*(volatile u8 *)0x2000cd12)
#define REMOTE_KEYS (*(volatile u8 *)0x2000cd2b)
#define REMOTE_CMD 0x05
// Looks for a command from USB and runs it: what the main loop calls, on
// its pass and while it goes round for remote control.
#define usb_poll FW(0x08034184, u32 (*)(u8 *key))
// 1 from when remote control was turned on until the banner is drawn: in
// the patch's memory, set before it is ever looked at.
#define BANNER_DUE (*(volatile u8 *)0x2000ff20)

// What the device is, in SCOPE_STATE[0].
#define MODE_SCOPE 0
#define MODE_DMM 1

// The screen, 320 by 240, colours of 5, 6 and 5 bits. These three are what
// the stock code draws "This model has no AWG" with, at 0x080369fc for the
// key and at 0x08032fce for USB: a frame, the filling one pixel inside it,
// and the text in the middle of that, in the font of 8 by 11.
#define draw_frame FW(0x08005d64, void (*)(u32 left, u32 top, u32 right, u32 bottom, u32 colour))
#define draw_fill \
    FW(0x08005ddc, void (*)(u32 left, u32 top, u32 right, u32 bottom, u32 corner, u32 colour))
#define draw_text_centred \
    FW(0x08005914, \
       void (*)(const char *text, u32 left, u32 top, u32 right, u32 bottom, u32 colour, u32 back, \
                u32 unused))
#define WHITE 0xffff
#define GREY 0x528a
#define BLACK 0
#define BANNER_LEFT 29
#define BANNER_RIGHT 291
// Where the stock banner is with the scope on the screen, and where with the
// multimeter: above its reading, where there is nothing else.
#define BANNER_TOP_SCOPE 62
#define BANNER_TOP_DMM 32
#define BANNER_HEIGHT 25

#define PACKET 64

// How long to wait for the host to take a packet: about half a second at the
// 72 MHz the device runs at. The main loop of the firmware stands still that
// long, once, if the host asks for data and does not read it.
#define SEND_SPINS 4000000u

// ------------------------------------------------------------------ the patch

// Sends `len` bytes of TX and waits until the host has them. 0 if it did not
// take them: then the endpoint is told to hold the packet back, so that it
// does not turn up as the reply to whatever is asked next.
static int send_wait(u16 len)
{
    TX_LEN = len;
    TX_DONE = 0;
    usb_send();
    for (u32 spins = SEND_SPINS; spins != 0; spins--) {
        if (TX_DONE == 0xff) {
            return 1;
        }
    }
    usb_set_tx_status(1, EP_TX_NAK);
    return 0;
}

// Sends `len` bytes from `data` in packets, each after the one before is
// taken. 0 if the host stopped reading.
static int stream(const u8 *data, u32 len)
{
    while (len != 0) {
        u32 n = len < PACKET ? len : PACKET;
        for (u32 i = 0; i < n; i++) {
            TX[i] = data[i];
        }
        if (!send_wait((u16)n)) {
            return 0;
        }
        data += n;
        len -= n;
    }
    return 1;
}

// Scope read 0x16, the capture, with 1 in the last byte of the command: all
// of it is sent for the one request, where the stock firmware wants a request
// for each packet. 0 if the request is not such a one and the stock code is
// to handle it.
//
// What is sent is what the stock code sends: the same samples, or the same
// twelve bytes if there is no capture. The stock position is put to the
// start, so such a request also ends a stock read that was left in the middle.
//
// A stock request goes to the stock code, with the position put to the start
// if it is not below what is asked for. The stock code takes what is asked
// for less the position for the number of bytes left, and the low byte of it
// for how many to copy to TX: with a position beyond, which a read that was
// left in the middle leaves for a shorter one, and for a request for no
// bytes, up to 255 bytes of samples go to the 64 of TX and over the settings
// behind it, the limits of the trigger and the cursors among them. The
// firmware saves those to its flash.
int patch_read_capture(void)
{
    // The device adds the two values up, to 16 bits.
    u16 total = (u16)((CMD[5] | (CMD[6] << 8)) + (CMD[7] | (CMD[8] << 8)));

    if (CMD[9] != 1) {
        if (CAPTURE_POSITION >= total) {
            CAPTURE_POSITION = 0;
        }
        return 0;
    }

    CAPTURE_POSITION = 0;
    // No more than there is room for: the host gets less than it asked for.
    if (total > CAPTURE_SIZE) {
        total = CAPTURE_SIZE;
    }
    if (total == 0) {
        // Nothing to take: an empty packet, and the scope is left alone.
        TX_LEN = 0;
        usb_send();
        return 1;
    }

    if (SCOPE_STATE[2] == 1) {
        scope_set_state(2);
        scope_run(0);
    }

    if ((int16_t)capture_fetch(total, 0, total, TX) == -1) {
        static const u8 not_ready[12] = {0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff};
        for (u32 i = 0; i < sizeof(not_ready); i++) {
            TX[i] = not_ready[i];
        }
        TX_LEN = sizeof(not_ready);
        usb_send();
        return 1;
    }

    stream(CAPTURE, total);
    scope_run(1);
    return 1;
}

// Scope read 0x17, all of the sample memory: one channel after the other, of
// those that are on. The stock code puts each packet to the endpoint without
// waiting for the one before to be taken, so most of them are lost. This
// sends the same bytes, each packet after the one before, and an empty packet
// after the last: the data is always whole packets, and so the host can tell
// where it ends without knowing how deep the memory is.
void patch_read_memory(void)
{
    memory_fetch();

    u8 on = channels_on();
    u8 first = 0;
    if (on == 0) {
        // The stock code sends one byte of whatever is there.
        TX_LEN = 1;
        usb_send();
        return;
    }
    if (on == 1 && channel_on(0) != 1) {
        first = 1;
    }

    u32 depth = MEMORY_DEPTHS[MEMORY_DEPTH_INDEX];
    for (u8 channel = first; channel < first + on; channel++) {
        if (!stream(MEMORY + channel * MEMORY_CHANNEL, depth)) {
            return;
        }
    }
    send_wait(0);
}

static int config_valid(void)
{
    return CONFIG[0] == CONFIG_MARK_0 && CONFIG[1] == CONFIG_MARK_1 &&
           CONFIG[CONFIG_CHECK] ==
               (u8)~(CONFIG[CONFIG_PULSE] ^ CONFIG[CONFIG_SETTLE] ^ CONFIG[CONFIG_FLAGS]);
}

static void input_write(u8 channel, u8 value)
{
    const u8 message[3] = {REGISTER_INPUT, channel, value};
    gpio_reset(GPIOA, SPI_SELECT);
    spi_write(message, sizeof(message));
    gpio_set(GPIOA, SPI_SELECT);
}

// The control byte of a channel's input stage, as the stock code at
// 0x0800ec52 sets it for whether the channel is on. That code runs whenever
// the scope is started, which it is after every capture that is read, and
// sets the byte it has set before, with a pulse on the coil that was pulsed
// last: 100 ms for each channel, and what keeps the device from more than
// four or five captures a second.
//
// The pulse can not be left out: without it the relay moves, audibly, and
// the channel is as if AC coupled, although the relay stays put while the
// scope runs on its own. Why the reading of a capture needs it is not known.
// It can be far shorter: 1 ms of pulse and 1 ms of waiting were seen to do,
// and no waiting at all not to.
//
// If the byte is the one that was set last, and a timing was set with
// RESTART_CMD, the pulse is given with that timing. Any other byte, and every
// byte as long as no timing was set, goes the stock way.
static void input_set(u8 channel, u8 value, u8 last, void (*stock)(u8 value))
{
    if (value != last || !config_valid()) {
        stock(value);
        return;
    }
    if ((CONFIG[CONFIG_FLAGS] & RESTART_SKIP_OFF) && (value & INPUT_CHANNEL_OFF)) {
        input_write(channel, value & (u8)~INPUT_COILS);
        return;
    }
    input_write(channel, value);
    delay_ms(CONFIG[CONFIG_PULSE]);
    input_write(channel, value & (u8)~INPUT_COILS);
    delay_ms(CONFIG[CONFIG_SETTLE]);
}

void patch_input_set_1(u8 value)
{
    input_set(0, value, INPUT_LAST_1, input_set_1);
}

void patch_input_set_2(u8 value)
{
    input_set(1, value, INPUT_LAST_2, input_set_2);
}

// Device read RESTART_CMD: the timing of the pulse when the scope is started
// again, in ms, and flags. With RESTART_SET in the fourth value byte the
// first three are taken over: the pulse, the waiting after it and the flags.
// A pulse or a waiting of 0 puts the stock timing back. The reply tells what
// is in force. Only fills the reply, as patch_info does.
void patch_restart(void)
{
    if (CMD[8] == RESTART_SET) {
        if (CMD[5] != 0 && CMD[6] != 0) {
            CONFIG[CONFIG_PULSE] = CMD[5];
            CONFIG[CONFIG_SETTLE] = CMD[6];
            CONFIG[CONFIG_FLAGS] = CMD[7];
            CONFIG[CONFIG_CHECK] = (u8)~(CMD[5] ^ CMD[6] ^ CMD[7]);
            CONFIG[1] = CONFIG_MARK_1;
            CONFIG[0] = CONFIG_MARK_0;
        } else {
            CONFIG[0] = 0;
        }
    }
    int valid = config_valid();
    TX[0] = 0x55;
    TX[1] = 7;
    TX[2] = 0x03;
    TX[3] = RESTART_CMD;
    TX[4] = valid ? CONFIG[CONFIG_PULSE] : INPUT_PULSE_STOCK;
    TX[5] = valid ? CONFIG[CONFIG_SETTLE] : INPUT_SETTLE_STOCK;
    TX[6] = valid ? CONFIG[CONFIG_FLAGS] : 0;
    TX_LEN = 7;
}

static void drops_check(void)
{
    if (DROPS[0] != DROPS_MARK) {
        DROPS[DROPS_BAD_READS] = 0;
        DROPS[DROPS_DROPPED] = 0;
        DROPS[DROPS_LAST_END] = 0;
        DROPS[DROPS_REREAD] = 0;
        DROPS[0] = DROPS_MARK;
    }
}

static int capture_end_bad(void)
{
    fpga_read_end();
    u16 end = (u16)(FPGA_END_LOW | (FPGA_END_HIGH << 8));
    if (end <= CAPTURE_END_MOST) {
        return 0;
    }
    drops_check();
    DROPS[DROPS_BAD_READS]++;
    DROPS[DROPS_LAST_END] = end;
    return 1;
}

// In place of the read of the FPGA's status at the start of the stock code
// that fetches a capture, 0x0801115e, which then takes what the status says.
//
// The end address of the capture is among what the FPGA may not answer, and
// 0xffff is not in its memory. The code that draws the screen looks for
// that, prints "bad end address" to the serial port and draws nothing. The
// code for USB does not look and takes its samples from the wrong place.
// Here the address is read again, and if it stays out of range the capture
// is not sent: the scope is started for the next one, and the status is made
// to say that there is none yet.
//
// The stock code reads the address itself right after, 0x0801118e, and
// that read may be the one that is not answered: patch.py takes it out, so
// that the address that was looked at here is the one that is used.
void patch_capture_status(u8 unused)
{
    fpga_read_status(unused);
    u8 status = FPGA_STATUS;
    if (status == 0xff || !(status & FPGA_STATUS_CAPTURED)) {
        return;
    }
    u32 tries = FPGA_TRIES;
    while (capture_end_bad()) {
        if (--tries != 0) {
            continue;
        }
        DROPS[DROPS_DROPPED]++;
        scope_run(1);
        FPGA_STATUS = 0;
        return;
    }
}

// Whether what was fetched is the same sample all over, or the same two in
// turn: with both channels on theirs alternate.
static int capture_flat(u16 length)
{
    for (u32 i = 2; i < length; i++) {
        if (CAPTURE[i] != CAPTURE[i - 2]) {
            return 0;
        }
    }
    return length > 2;
}

// In place of the read of the samples in the stock code that fetches a
// capture. If the FPGA did not answer, every sample is what 0xff comes to on
// the screen, 255 mostly. A flat line that was captured looks the same, so
// one is read again: if it comes out as before it is what it is, if not,
// the read that was not flat is the one that was answered. Two flat lines
// that differ are settled by a third read.
void patch_capture_samples(u16 length, u8 address_low, u8 address_high, u8 channels, u8 channel)
{
    fpga_read_capture(length, address_low, address_high, channels, channel);
    if (!capture_flat(length)) {
        return;
    }
    u8 first[2] = {CAPTURE[0], CAPTURE[1]};
    fpga_read_capture(length, address_low, address_high, channels, channel);
    if (capture_flat(length)) {
        if (CAPTURE[0] == first[0] && CAPTURE[1] == first[1]) {
            return;
        }
        fpga_read_capture(length, address_low, address_high, channels, channel);
    }
    drops_check();
    DROPS[DROPS_REREAD]++;
}

// Device read DROPS_CMD: how often an end address was out of range, how many
// captures were dropped for it, the last such address, and how many
// captures had other samples when read again, 16 bits each.
// Only fills the reply.
void patch_drops(void)
{
    drops_check();
    TX[0] = 0x55;
    TX[1] = 4 + 2 * DROPS_VALUES;
    TX[2] = 0x03;
    TX[3] = DROPS_CMD;
    for (u32 i = 0; i < DROPS_VALUES; i++) {
        u16 value = DROPS[1 + i];
        TX[4 + 2 * i] = (u8)value;
        TX[5 + 2 * i] = (u8)(value >> 8);
    }
    TX_LEN = 4 + 2 * DROPS_VALUES;
}

static u32 banner_top(void)
{
    return SCOPE_STATE[0] == MODE_DMM ? BANNER_TOP_DMM : BANNER_TOP_SCOPE;
}

// Device setting REMOTE_CMD, in place of the stock code for it, 0x08033274,
// which sets the same two variables and draws nothing: the screen stood
// still and did not tell why.
//
// The banner can not be drawn here. The command is run in the middle of a
// pass of the main loop, and the rest of that pass draws the screen once
// more, over it: it is drawn by patch_remote_poll, once the loop goes round
// for remote control.
//
// With the scope on the screen, nothing has to be taken away afterwards:
// once the main loop is let on, the code that draws the traces, 0x0800ad80,
// draws every column of their area anew, each pass, running or stopped. The
// multimeter only draws its reading over, so there the banner is blacked
// out, as the stock code does with its own. With the generator on the
// screen nothing is drawn: nothing was found that would bring that screen
// back.
void patch_remote(void)
{
    u8 on = CMD[5];
    if (on > 1) {
        return;
    }
    u8 mode = SCOPE_STATE[0];
    u8 due = 0;
    if (on != REMOTE && (mode == MODE_SCOPE || mode == MODE_DMM)) {
        if (on) {
            due = 1;
        } else if (mode == MODE_DMM && BANNER_DUE != 1) {
            u32 top = banner_top();
            draw_fill(BANNER_LEFT, top, BANNER_RIGHT, top + BANNER_HEIGHT, 0, BLACK);
        }
    }
    BANNER_DUE = due;
    REMOTE = on;
    REMOTE_KEYS = 0;
}

// In place of the call of usb_poll with which the main loop goes round for
// remote control, 0x080368b8: nothing draws the screen from here on, so
// what is drawn now stays.
u32 patch_remote_poll(u8 *key)
{
    if (BANNER_DUE == 1) {
        BANNER_DUE = 0;
        u32 top = banner_top();
        u32 bottom = top + BANNER_HEIGHT;
        draw_frame(BANNER_LEFT, top, BANNER_RIGHT, bottom, WHITE);
        draw_fill(BANNER_LEFT + 1, top + 1, BANNER_RIGHT - 1, bottom - 1, 0, GREY);
        draw_text_centred("Remote control", BANNER_LEFT + 1, top + 1, BANNER_RIGHT - 1, bottom - 1,
                          WHITE, GREY, 0);
    }
    return usb_poll(key);
}

// Device read PATCH_INFO_CMD: tells that the patch is there and what it can
// do. The stock firmware knows no such command and sends its last reply once
// more. Only fills the reply: the stock code it returns to sends it.
void patch_info(void)
{
    TX[0] = 0x55;
    TX[1] = 6;
    TX[2] = 0x03;
    TX[3] = PATCH_INFO_CMD;
    TX[4] = PATCH_VERSION;
    TX[5] = PATCH_FEATURE_STREAM | PATCH_FEATURE_MEMORY | PATCH_FEATURE_RESTART |
            PATCH_FEATURE_REREAD | PATCH_FEATURE_BANNER;
    TX_LEN = 6;
}

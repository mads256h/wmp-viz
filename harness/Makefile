CC      := i686-w64-mingw32-gcc
CFLAGS  := -O2 -fno-omit-frame-pointer -std=c11 -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers -Wno-cast-function-type
LDLIBS  := -lole32 -loleaut32 -luuid -lgdi32 -luser32 -ladvapi32
BUILD   := ../build/harness

all: $(BUILD)/harness.exe $(BUILD)/sa_harness.exe $(BUILD)/stretch_probe.exe $(BUILD)/wmpdbg.exe

$(BUILD)/harness.exe: harness.c wmpeffects.h | $(BUILD)
	$(CC) $(CFLAGS) -o $@ harness.c $(LDLIBS)

$(BUILD)/sa_harness.exe: sa_harness.c | $(BUILD)
	$(CC) $(CFLAGS) -o $@ sa_harness.c -lole32 -luuid

$(BUILD)/stretch_probe.exe: stretch_probe.c | $(BUILD)
	$(CC) $(CFLAGS) -o $@ stretch_probe.c -lgdi32 -luser32

$(BUILD):
	mkdir -p $@

clean:
	rm -rf $(BUILD)

.PHONY: all clean

$(BUILD)/wmpdbg.exe: wmpdbg.c | $(BUILD)
	$(CC) $(CFLAGS) -o $@ wmpdbg.c

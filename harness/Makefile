CC      := i686-w64-mingw32-gcc
CFLAGS  := -O2 -fno-omit-frame-pointer -std=c11 -Wall -Wextra -Wno-unused-parameter -Wno-missing-field-initializers -Wno-cast-function-type
LDLIBS  := -lole32 -loleaut32 -luuid -lgdi32 -luser32
BUILD   := ../build/harness

$(BUILD)/harness.exe: harness.c wmpeffects.h | $(BUILD)
	$(CC) $(CFLAGS) -o $@ harness.c $(LDLIBS)

$(BUILD):
	mkdir -p $@

clean:
	rm -rf $(BUILD)

.PHONY: clean

lib := target/driver-src/libASPL
sources := $(wildcard $(lib)/src/*.cpp) drivers/macos/Driver.cpp
objects := $(addprefix target/hal/,$(sources:.cpp=.o))
target/release/RustCuster.driver/Contents/MacOS/RustCusterHAL: $(objects)
	clang++ -bundle -framework CoreAudio -framework CoreFoundation -o $@ $^
target/hal/%.o: %.cpp
	@mkdir -p $(dir $@)
	@clang++ -std=c++17 -MMD -O2 -Wno-invalid-offsetof -I$(lib)/include -c $< -o $@
-include $(objects:.o=.d)

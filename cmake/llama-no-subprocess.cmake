# Included by CMake after every project() of the llama.cpp build of llama-cpp-sys-2, through
# CMAKE_PROJECT_INCLUDE in .cargo/config.toml. AGENTS.md: no external processes.
# LLAMA_SUBPROCESS OFF leaves out llama.cpp's process spawning (common/subproc.cpp and the
# sheredom subprocess.h code); MTMD_VIDEO OFF leaves out mtmd's video input, which starts
# ffmpeg and ffprobe from PATH. The cache entries are set before llama.cpp's own option() and
# set(... CACHE ...) lines, which do not overwrite an entry that exists.
set(LLAMA_SUBPROCESS OFF CACHE BOOL "Rezzer: no external processes" FORCE)
set(MTMD_VIDEO OFF CACHE BOOL "Rezzer: no external processes" FORCE)

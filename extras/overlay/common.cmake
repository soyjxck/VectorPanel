# Build the native Direct3D renderer and its baked font atlas.
if(NOT WIN32 OR NOT MSVC OR NOT CMAKE_VS_PLATFORM_NAME MATCHES "^(x64|Win32)$")
    message(FATAL_ERROR "Use a Visual Studio generator with -A x64 or -A Win32")
endif()

include(FetchContent)
FetchContent_Declare(imgui
    SOURCE_SUBDIR misc
    URL https://codeload.github.com/ocornut/imgui/zip/144727fad6ded3055d388dadc4072c9c25ee1891
    URL_HASH SHA256=a246cf3d961e295d2a1ab0c46fbe98fddbc10c594a6b49890d5b37789f630fe8)
FetchContent_MakeAvailable(imgui)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
set(CMAKE_CXX_STANDARD 17)
add_compile_definitions(WIN32_LEAN_AND_MEAN NOMINMAX UNICODE _UNICODE)
add_compile_options(/utf-8 /guard:cf)
add_link_options(/guard:cf)
include_directories(SYSTEM "${imgui_SOURCE_DIR}")
set(imgui_sources
    "${imgui_SOURCE_DIR}/imgui.cpp"
    "${imgui_SOURCE_DIR}/imgui_draw.cpp"
    "${imgui_SOURCE_DIR}/imgui_widgets.cpp"
    "${imgui_SOURCE_DIR}/imgui_tables.cpp")

# Bake once at build time so the renderer doesn't load files or parse fonts.
set(face "${CMAKE_CURRENT_LIST_DIR}/../../assets/fonts/HostGrotesk_500Medium.ttf")
set(atlas "${CMAKE_CURRENT_BINARY_DIR}/atlas.inc")
add_executable(bake_font "${CMAKE_CURRENT_LIST_DIR}/bake.cpp")
add_custom_command(OUTPUT "${atlas}"
    COMMAND bake_font "${face}" "${atlas}"
    DEPENDS bake_font "${face}" VERBATIM)
include_directories("${CMAKE_CURRENT_LIST_DIR}" "${CMAKE_CURRENT_BINARY_DIR}")

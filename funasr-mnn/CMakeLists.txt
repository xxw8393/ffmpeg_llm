cmake_minimum_required(VERSION 3.16)
project(funasr_mnn LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# 需与 MNN 构建时的 MNN_WIN_RUNTIME_MT 一致；/MT 让 exe 不依赖 VC++ 运行库。
option(FUNASR_WIN_RUNTIME_MT "Use static MSVC runtime (/MT)" OFF)
if(FUNASR_WIN_RUNTIME_MT)
  set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
endif()

add_executable(funasr-mnn src/main.cpp src/frontend.cpp src/decode.cpp)

# 可选：传入 -DMNN_ROOT=/path/to/MNN 时链接真实 MNN 运行时
set(MNN_ROOT "" CACHE PATH "Path to MNN install prefix (with include/ and lib/)")
if(MNN_ROOT)
  message(STATUS "Enabling MNN runtime from ${MNN_ROOT}")
  target_compile_definitions(funasr-mnn PRIVATE HAVE_MNN=1)
  target_include_directories(funasr-mnn PRIVATE "${MNN_ROOT}/include")
  find_library(MNN_LIB NAMES MNN libMNN
    PATHS
      "${MNN_ROOT}/lib"
      "${MNN_ROOT}/lib/Release"
      "${MNN_ROOT}/build"
      "${MNN_ROOT}/build/Release"
    REQUIRED)
  if(CMAKE_SYSTEM_NAME STREQUAL "Linux" AND MNN_LIB MATCHES "\\.a$")
    # MNN 靠静态初始化注册算子，静态链接时需整库载入。
    find_package(Threads REQUIRED)
    target_link_libraries(funasr-mnn PRIVATE
      "-Wl,--whole-archive,${MNN_LIB},--no-whole-archive"
      Threads::Threads ${CMAKE_DL_LIBS})
  else()
    target_link_libraries(funasr-mnn PRIVATE "${MNN_LIB}")
  endif()
  if(MSVC)
    target_compile_options(funasr-mnn PRIVATE /utf-8)
    target_compile_definitions(funasr-mnn PRIVATE NOMINMAX)
    target_link_options(funasr-mnn PRIVATE /STACK:8388608)
  endif()
  if(APPLE)
    target_link_libraries(funasr-mnn PRIVATE
      "-framework Foundation"
      "-framework Metal"
      "-framework CoreGraphics"
      "-framework CoreFoundation"
      objc
    )
  endif()
  set_target_properties(funasr-mnn PROPERTIES
    BUILD_RPATH "${MNN_ROOT}/lib"
    INSTALL_RPATH "${MNN_ROOT}/lib"
  )
else()
  message(STATUS "MNN_ROOT not set; building CLI scaffold without MNN runtime.")
endif()

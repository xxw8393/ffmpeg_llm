cmake_minimum_required(VERSION 3.16)
project(funasr_mnn LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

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
  target_link_libraries(funasr-mnn PRIVATE "${MNN_LIB}")
  if(MSVC)
    target_compile_options(funasr-mnn PRIVATE /utf-8)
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

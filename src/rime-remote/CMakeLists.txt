cmake_minimum_required(VERSION 3.16)
project(rime-remote LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

# librime links these targets from a parent directory. Promote only imports
# created here, never targets supplied by the embedding build.
if(NOT TARGET protobuf::libprotobuf)
  find_package(Protobuf CONFIG QUIET)
  if(NOT Protobuf_FOUND)
    find_package(Protobuf MODULE REQUIRED)
  endif()
  set_property(TARGET protobuf::libprotobuf PROPERTY IMPORTED_GLOBAL TRUE)
endif()
if(NOT TARGET gRPC::grpc++)
  find_package(gRPC CONFIG REQUIRED)
  set_property(TARGET gRPC::grpc++ PROPERTY IMPORTED_GLOBAL TRUE)
endif()

# A symlink under librime/plugins can point into a separate source tree.
get_filename_component(REMOTE_SOURCE_DIR "${CMAKE_CURRENT_SOURCE_DIR}" REALPATH)
set(PROTO_ROOT "${REMOTE_SOURCE_DIR}/../grpc-contract-v2/proto")
if(NOT EXISTS "${PROTO_ROOT}/rime_service.proto")
  set(PROTO_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../../../deps/sogou/src/grpc-contract-v2/proto")
endif()
if(NOT EXISTS "${PROTO_ROOT}/rime_service.proto")
  message(FATAL_ERROR "Missing grpc-contract-v2/proto/rime_service.proto beside rime-remote or under deps/sogou/src")
endif()
set(PROTO_FILE "${PROTO_ROOT}/rime_service.proto")
set(GEN_DIR "${CMAKE_CURRENT_BINARY_DIR}/generated")

file(MAKE_DIRECTORY "${GEN_DIR}")

add_custom_command(
  OUTPUT
    "${GEN_DIR}/rime_service.pb.cc"
    "${GEN_DIR}/rime_service.pb.h"
    "${GEN_DIR}/rime_service.grpc.pb.cc"
    "${GEN_DIR}/rime_service.grpc.pb.h"
  COMMAND protobuf::protoc
  ARGS
    --proto_path=${PROTO_ROOT}
    --cpp_out=${GEN_DIR}
    --grpc_out=${GEN_DIR}
    --plugin=protoc-gen-grpc=$<TARGET_FILE:gRPC::grpc_cpp_plugin>
    ${PROTO_FILE}
  DEPENDS ${PROTO_FILE}
  VERBATIM
)

set(plugin_src
  src/remote_module.cc
  src/remote_config.cc
  src/remote_context.cc
  src/remote_processor.cc
  src/remote_segmentor.cc
  src/remote_translator.cc
  src/client/grpc_client.cc
  "${GEN_DIR}/rime_service.pb.cc"
  "${GEN_DIR}/rime_service.grpc.pb.cc"
)

if(DEFINED rime_library)
  # Built as part of librime.
  add_library(rime-remote-objs OBJECT ${plugin_src})
  # Weasel owns the Windows endpoint. Other hosts keep the stock gRPC client.
  if(WIN32)
    set(WEASEL_HVSOCK_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../../../WeaselHvsock"
        CACHE PATH "Optional Weasel Hyper-V gRPC transport source directory")
    if(EXISTS "${WEASEL_HVSOCK_DIR}/HvSocketChannel.cc")
      target_sources(rime-remote-objs PRIVATE "${WEASEL_HVSOCK_DIR}/HvSocketChannel.cc")
      target_include_directories(rime-remote-objs PRIVATE "${WEASEL_HVSOCK_DIR}")
      target_compile_definitions(rime-remote-objs PRIVATE WEASEL_HVSOCK=1)
    endif()
  endif()
  target_include_directories(rime-remote-objs PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
    ${GEN_DIR}
  )
  target_link_libraries(rime-remote-objs PRIVATE
    gRPC::grpc++ protobuf::libprotobuf
    "$<$<PLATFORM_ID:Windows>:mpr;wsock32;ws2_32;crypt32;bcrypt>"
  )

  if(BUILD_SHARED_LIBS)
    set_target_properties(rime-remote-objs PROPERTIES POSITION_INDEPENDENT_CODE ON)
  endif()

  set(plugin_name rime-remote PARENT_SCOPE)
  set(plugin_objs $<TARGET_OBJECTS:rime-remote-objs> PARENT_SCOPE)
  set(plugin_deps ${rime_library} gRPC::grpc++ protobuf::libprotobuf PARENT_SCOPE)
  set(plugin_modules "remote" PARENT_SCOPE)
else()
  # Standalone build (not integrated into librime).
  find_package(PkgConfig REQUIRED)
  pkg_check_modules(RIME REQUIRED IMPORTED_TARGET rime)

  add_library(rime-remote SHARED ${plugin_src})
  target_include_directories(rime-remote PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
    ${GEN_DIR}
  )
  target_link_libraries(rime-remote PRIVATE
    PkgConfig::RIME
    gRPC::grpc++ protobuf::libprotobuf
  )

  option(RIME_REMOTE_BUILD_TESTS "Build offline configuration and snapshot checks" OFF)
  if(RIME_REMOTE_BUILD_TESTS)
    enable_testing()
    add_executable(rime-remote-test tests/remote_test.cc)
    target_include_directories(rime-remote-test PRIVATE src "${GEN_DIR}")
    target_link_libraries(rime-remote-test PRIVATE
      rime-remote PkgConfig::RIME gRPC::grpc++ protobuf::libprotobuf)
    add_test(NAME rime-remote-test COMMAND rime-remote-test)
  endif()
endif()

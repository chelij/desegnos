cmake_minimum_required(VERSION 3.21)
if(APPLE)
  project(desegnos_cef_worker LANGUAGES C CXX OBJCXX)
else()
  project(desegnos_cef_worker LANGUAGES C CXX)
endif()

file(TO_CMAKE_PATH "${CEF_ROOT}" CEF_ROOT)
if(NOT IS_DIRECTORY "${CEF_ROOT}/cmake")
  message(FATAL_ERROR "Set CEF_ROOT to the extracted pinned CEF SDK")
endif()
list(APPEND CMAKE_MODULE_PATH "${CEF_ROOT}/cmake")
find_package(CEF REQUIRED)
if(NOT USE_SANDBOX)
  message(FATAL_ERROR "The Desegnos editor canvas requires the Chromium sandbox")
endif()
if(OS_LINUX)
  # Do not let a libcef.so in the launcher's working directory precede ours.
  list(REMOVE_ITEM CEF_LINKER_FLAGS "-Wl,-rpath,.")
endif()
add_subdirectory("${CEF_LIBCEF_DLL_WRAPPER_PATH}" libcef_dll_wrapper)

set(worker desegnos-cef-worker)
set(notices "${CEF_ROOT}/LICENSE.txt" "${CEF_ROOT}/CREDITS.html")
if(NOT OS_MAC)
  ADD_LOGICAL_TARGET(libcef_lib "${CEF_LIB_DEBUG}" "${CEF_LIB_RELEASE}")
endif()

function(link_worker target)
  target_compile_features(${target} PRIVATE cxx_std_20)
  target_link_libraries(${target} PRIVATE libcef_dll_wrapper ${CEF_STANDARD_LIBS})
  if(NOT OS_MAC)
    target_link_libraries(${target} PRIVATE libcef_lib)
  endif()
endfunction()

if(OS_MAC)
  set_source_files_properties(worker.cc PROPERTIES LANGUAGE OBJCXX)
  add_executable(${worker} MACOSX_BUNDLE worker.cc)
  SET_EXECUTABLE_TARGET_PROPERTIES(${worker})
  link_worker(${worker})
  set_target_properties(${worker} PROPERTIES
    MACOSX_BUNDLE_INFO_PLIST "${CMAKE_CURRENT_SOURCE_DIR}/Info.plist.in"
    MACOSX_BUNDLE_GUI_IDENTIFIER "com.desegnos.cef-worker"
    OBJCXX_STANDARD 20 OBJCXX_STANDARD_REQUIRED TRUE)
  COPY_MAC_FRAMEWORK("${worker}" "${CEF_BINARY_DIR}" "$<TARGET_BUNDLE_DIR:${worker}>")

  # Chromium selects a helper by process type. Each helper loads CEF from the
  # enclosing worker bundle and initializes its sandbox before entering CEF.
  foreach(suffixes IN LISTS CEF_HELPER_APP_SUFFIXES)
    string(REPLACE ":" ";" suffix "${suffixes}")
    list(GET suffix 0 name_suffix)
    list(GET suffix 1 target_suffix)
    list(GET suffix 2 id_suffix)
    set(helper "cef_helper${target_suffix}")
    set(helper_name "${worker} Helper${name_suffix}")
    add_executable(${helper} MACOSX_BUNDLE worker.cc)
    SET_EXECUTABLE_TARGET_PROPERTIES(${helper})
    link_worker(${helper})
    target_compile_definitions(${helper} PRIVATE DESEGNOS_CEF_HELPER)
    set_target_properties(${helper} PROPERTIES
      OUTPUT_NAME "${helper_name}"
      MACOSX_BUNDLE_INFO_PLIST "${CMAKE_CURRENT_SOURCE_DIR}/Info.plist.in"
      MACOSX_BUNDLE_GUI_IDENTIFIER "com.desegnos.cef-worker.helper${id_suffix}"
      OBJCXX_STANDARD 20 OBJCXX_STANDARD_REQUIRED TRUE)
    add_dependencies(${worker} ${helper})
    add_custom_command(TARGET ${worker} POST_BUILD VERBATIM
      COMMAND "${CMAKE_COMMAND}" -E copy_directory
              "$<TARGET_BUNDLE_DIR:${helper}>"
              "$<TARGET_BUNDLE_DIR:${worker}>/Contents/Frameworks/${helper_name}.app")
  endforeach()
  install(TARGETS ${worker} BUNDLE DESTINATION .)
  install(FILES ${notices} DESTINATION "${worker}.app/Contents/Resources")
elseif(OS_WINDOWS)
  # Current CEF distributions put sandbox startup in bootstrap.exe. It
  # handles every process type and loads the same-name client DLL.
  add_library(${worker} SHARED worker.cc)
  SET_LIBRARY_TARGET_PROPERTIES(${worker})
  link_worker(${worker})
  install(TARGETS ${worker} RUNTIME DESTINATION .)
  install(PROGRAMS "${CEF_ROOT}/Release/bootstrap.exe" DESTINATION . RENAME "${worker}.exe")
  install(DIRECTORY "${CEF_ROOT}/Release/" "${CEF_ROOT}/Resources/" DESTINATION .
    PATTERN "*.lib" EXCLUDE PATTERN "*.pdb" EXCLUDE PATTERN "*.exe" EXCLUDE)
  install(FILES ${notices} DESTINATION .)
  install(CODE [[
    execute_process(
      COMMAND icacls "${CMAKE_INSTALL_PREFIX}" "/grant" "*S-1-15-2-2:(OI)(CI)(RX)"
      RESULT_VARIABLE acl_result)
    if(NOT acl_result EQUAL 0)
      message(FATAL_ERROR "Could not grant the CEF AppContainer access to its runtime")
    endif()
  ]])
elseif(OS_LINUX)
  add_executable(${worker} worker.cc)
  SET_EXECUTABLE_TARGET_PROPERTIES(${worker})
  link_worker(${worker})
  set_target_properties(${worker} PROPERTIES INSTALL_RPATH "$ORIGIN" BUILD_WITH_INSTALL_RPATH TRUE)
  install(TARGETS ${worker} DESTINATION .)
  # Portable archives cannot ship a root-owned setuid file. The worker uses
  # Chromium's unprivileged namespace sandbox; restricted hosts fail closed.
  # Keep the SDK intact, but don't bundle its Linux DWARF and static symbols.
  set(runtime_cef "${CMAKE_CURRENT_BINARY_DIR}/runtime/libcef.so")
  add_custom_command(OUTPUT "${runtime_cef}"
    COMMAND "${CMAKE_COMMAND}" -E make_directory "${CMAKE_CURRENT_BINARY_DIR}/runtime"
    COMMAND "${CMAKE_STRIP}" --strip-unneeded -o "${runtime_cef}" "${CEF_LIB_RELEASE}"
    DEPENDS "${CEF_LIB_RELEASE}"
    VERBATIM)
  add_custom_target(cef_runtime ALL DEPENDS "${runtime_cef}")
  install(FILES "${runtime_cef}" DESTINATION .)
  install(DIRECTORY "${CEF_ROOT}/Release/" "${CEF_ROOT}/Resources/" DESTINATION .
    PATTERN "chrome-sandbox" EXCLUDE PATTERN "libcef.so" EXCLUDE)
  install(FILES ${notices} DESTINATION .)
else()
  message(FATAL_ERROR "Unsupported CEF editor canvas platform")
endif()

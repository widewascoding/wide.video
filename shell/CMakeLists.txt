set(CMAKE_AUTORCC ON)

add_executable(wide.video
    src/main.cpp
    src/rpcclient.h
    src/rpcclient.cpp
    src/sessionhost.h
    src/sessionhost.cpp
    src/previewwidget.h
    src/previewwidget.cpp
    src/audiometer.h
    src/audiometer.cpp
    src/playback.h
    src/playback.cpp
    src/timelinewidget.h
    src/timelinewidget.cpp
    src/theme.h
    src/theme.cpp
    src/motion.h
    src/motion.cpp
    src/modalscrim.h
    src/modalscrim.cpp
    src/titlebar.h
    src/titlebar.cpp
    src/icons.h
    src/icons.cpp
    src/launcher.h
    src/launcher.cpp
    src/timecode.h
    src/library.h
    src/library.cpp
    src/dialogs.h
    src/dialogs.cpp
    src/keyframegraph.h
    src/keyframegraph.cpp
    src/paramslider.h
    src/paramslider.cpp
    src/mainwindow.h
    src/mainwindow.cpp
    src/processutil.h
    resources.qrc
    app.rc
)

if (MINGW)
    # Let windres resolve the icon path relative to shell/.
    set(CMAKE_RC_FLAGS "${CMAKE_RC_FLAGS} -I \"${CMAKE_CURRENT_SOURCE_DIR}\"")
endif ()

target_link_libraries(wide.video PRIVATE Qt6::Widgets Qt6::Network Qt6::Svg)
set_target_properties(wide.video PROPERTIES
    # Emit wide.video.exe directly into the project root, not a build subfolder.
    RUNTIME_OUTPUT_DIRECTORY "${CMAKE_SOURCE_DIR}"
    # GUI subsystem: no console window when launched from Explorer.
    WIN32_EXECUTABLE TRUE
)

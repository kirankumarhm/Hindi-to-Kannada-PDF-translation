cmake_minimum_required(VERSION 3.20)
project(indic_kannada_standalone LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
if(DEFINED CT2_INSTALL AND NOT CT2_INSTALL STREQUAL "")
    set(CMAKE_BUILD_RPATH "${CT2_INSTALL}/lib")
    set(CMAKE_INSTALL_RPATH "${CT2_INSTALL}/lib")
endif()

find_package(ctranslate2 CONFIG REQUIRED)
find_package(absl CONFIG REQUIRED)
find_package(ICU REQUIRED COMPONENTS i18n uc)
find_package(PkgConfig REQUIRED)
pkg_check_modules(SENTENCEPIECE REQUIRED IMPORTED_TARGET sentencepiece)
pkg_check_modules(PANGOCAIRO REQUIRED IMPORTED_TARGET pangocairo)

add_library(indic_standalone_native SHARED bridge.cpp pdf_writer.cpp)
target_link_libraries(indic_standalone_native PRIVATE
    CTranslate2::ctranslate2
    PkgConfig::SENTENCEPIECE
    PkgConfig::PANGOCAIRO
    absl::status
    ICU::i18n
    ICU::uc
)
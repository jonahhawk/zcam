@echo off
rem Builds the ZCAM Rhino 8 plug-in: the Rust engine first, then the .rhp next to it.
pushd "%~dp0.."
cargo build --release --lib || goto :fail
popd
pushd "%~dp0"
dotnet build ZCAM.csproj -c Release || goto :fail
echo.
echo Plug-in ready: %~dp0bin\Release\net7.0-windows\ZCAM.rhp
popd
exit /b 0
:fail
popd
exit /b 1

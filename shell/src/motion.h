#pragma once

/// Motion and accessibility helpers shared by the shell. Any shell animation
/// consults these so the interface follows the operating system's preference
/// for reduced motion.
namespace Motion {

/// True when the user prefers reduced motion. The offscreen platform also
/// reports reduced motion so automated captures never depend on a fade
/// finishing first.
bool reduced();

/// Returns `ms`, or 0 when reduced motion is requested.
int duration(int ms);

} // namespace Motion

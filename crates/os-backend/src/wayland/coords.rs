//! Conversion between captured pixels and compositor logical coordinates.

use agent_types::NormPoint;

/// Geometry of one captured stream.
///
/// `frame_px` is the negotiated PipeWire size. The other two fields describe
/// the same monitor in the compositor's logical coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamGeometry {
    pub frame_px: (u32, u32),
    pub logical_size: (i32, i32),
    pub logical_position: (i32, i32),
}

impl StreamGeometry {
    #[must_use]
    pub fn new(
        frame_px: (u32, u32),
        logical_size: (i32, i32),
        logical_position: (i32, i32),
    ) -> Self {
        Self {
            frame_px,
            logical_size,
            logical_position,
        }
    }

    /// Convert a fraction of this stream into logical compositor coordinates.
    ///
    /// PipeWire may capture at a different scale than the logical output. The
    /// scale is derived from the two sizes rather than assumed to be 1, 2, or
    /// any other particular value. The monitor offset is included because the
    /// RemoteDesktop absolute-motion API uses compositor coordinates.
    #[must_use]
    pub fn to_logical(&self, point: NormPoint) -> (f64, f64) {
        let (frame_width, frame_height) = self.frame_px;
        let (logical_width, logical_height) = self.logical_size;
        if frame_width == 0 || frame_height == 0 || logical_width <= 0 || logical_height <= 0 {
            return (
                f64::from(self.logical_position.0),
                f64::from(self.logical_position.1),
            );
        }

        let scale_x = f64::from(frame_width) / f64::from(logical_width);
        let scale_y = f64::from(frame_height) / f64::from(logical_height);
        let physical_x = point.x * f64::from(frame_width);
        let physical_y = point.y * f64::from(frame_height);
        (
            f64::from(self.logical_position.0) + physical_x / scale_x,
            f64::from(self.logical_position.1) + physical_y / scale_y,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f64, y: f64) -> NormPoint {
        NormPoint::new(x, y)
    }

    #[test]
    fn one_to_one() {
        let geometry = StreamGeometry::new((1920, 1080), (1920, 1080), (0, 0));
        assert_eq!(geometry.to_logical(point(0.5, 0.25)), (960.0, 270.0));
    }

    #[test]
    fn fractional_scale() {
        let geometry = StreamGeometry::new((2400, 1350), (1920, 1080), (0, 0));
        assert_eq!(geometry.to_logical(point(0.5, 0.5)), (960.0, 540.0));
    }

    #[test]
    fn two_times_scale() {
        let geometry = StreamGeometry::new((3840, 2160), (1920, 1080), (0, 0));
        assert_eq!(geometry.to_logical(point(1.0, 1.0)), (1920.0, 1080.0));
    }

    #[test]
    fn second_monitor_offset_is_preserved() {
        let geometry = StreamGeometry::new((2560, 1440), (1280, 720), (1280, 0));
        assert_eq!(geometry.to_logical(point(0.5, 0.5)), (1920.0, 360.0));
        assert_eq!(geometry.to_logical(point(0.0, 0.0)), (1280.0, 0.0));
    }

    #[test]
    fn invalid_geometry_does_not_produce_nan() {
        let geometry = StreamGeometry::new((0, 0), (0, 0), (10, 20));
        assert_eq!(geometry.to_logical(point(0.5, 0.5)), (10.0, 20.0));
    }
}

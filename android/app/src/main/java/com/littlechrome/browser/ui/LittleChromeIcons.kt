package com.littlechrome.browser.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp

/**
 * Lightweight inline Material-style 24dp vector icons replacing the ~18 MB
 * `androidx.compose.material:material-icons-extended` dependency.
 */
object LittleChromeIcons {

    private inline fun icon24(
        name: String,
        build: ImageVector.Builder.() -> Unit,
    ): ImageVector = ImageVector.Builder(
        name = name,
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply(build).build()

    private var _broom: ImageVector? = null
    val Broom: ImageVector
        get() = _broom ?: icon24("Broom") {
            path(fill = SolidColor(Color.Black)) {
                // Handle
                moveTo(19.36f, 2.72f)
                lineTo(20.78f, 4.14f)
                lineTo(14.55f, 10.36f)
                lineTo(13.14f, 8.95f)
                close()
                // Collar + bristles head
                moveTo(11.72f, 8.24f)
                lineTo(15.26f, 11.78f)
                curveTo(13.6f, 15.1f, 11.1f, 18.2f, 7.2f, 21.3f)
                lineTo(2.7f, 16.8f)
                curveTo(5.8f, 12.9f, 8.9f, 10.4f, 11.72f, 8.24f)
                close()
                moveTo(5.4f, 16.9f)
                lineTo(7.1f, 18.6f)
                lineTo(10.5f, 15.2f)
                lineTo(9.4f, 14.1f)
                lineTo(6.6f, 16.9f)
                close()
            }
        }.also { _broom = it }

    private var _eco: ImageVector? = null
    val Eco: ImageVector
        get() = _eco ?: icon24("Eco") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(6.05f, 8.05f)
                curveTo(3.32f, 10.78f, 3.32f, 15.22f, 6.05f, 17.95f)
                curveTo(7.42f, 19.32f, 9.21f, 20f, 11f, 20f)
                curveTo(12.79f, 20f, 14.58f, 19.32f, 15.95f, 17.95f)
                curveTo(19.99f, 13.91f, 20f, 4f, 20f, 4f)
                curveTo(20f, 4f, 10.09f, 4.01f, 6.05f, 8.05f)
                close()
                moveTo(14.54f, 16.54f)
                curveTo(12.83f, 18.25f, 10.18f, 18.43f, 8.27f, 17.09f)
                lineTo(13.66f, 11.7f)
                curveTo(14.05f, 11.31f, 14.05f, 10.68f, 13.66f, 10.29f)
                curveTo(13.27f, 9.9f, 12.64f, 9.9f, 12.25f, 10.29f)
                lineTo(6.87f, 15.67f)
                curveTo(5.57f, 13.76f, 5.76f, 11.15f, 7.46f, 9.46f)
                curveTo(9.94f, 6.98f, 15.32f, 6.23f, 17.95f, 6.05f)
                curveTo(17.77f, 8.68f, 17.02f, 14.06f, 14.54f, 16.54f)
                close()
            }
        }.also { _eco = it }

    private var _shield: ImageVector? = null
    val Shield: ImageVector
        get() = _shield ?: icon24("Shield") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(11.3f, 2.26f)
                lineTo(5.3f, 4.51f)
                curveTo(4.52f, 4.8f, 4f, 5.55f, 4f, 6.38f)
                verticalLineTo(11.09f)
                curveTo(4f, 16.14f, 7.41f, 20.85f, 12f, 22f)
                curveTo(16.59f, 20.85f, 20f, 16.14f, 20f, 11.09f)
                verticalLineTo(6.38f)
                curveTo(20f, 5.55f, 19.48f, 4.8f, 18.7f, 4.51f)
                lineTo(12.7f, 2.26f)
                curveTo(12.25f, 2.09f, 11.75f, 2.09f, 11.3f, 2.26f)
                close()
            }
        }.also { _shield = it }

    private var _translate: ImageVector? = null
    val Translate: ImageVector
        get() = _translate ?: icon24("Translate") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(12.87f, 15.07f)
                lineTo(10.33f, 12.56f)
                lineTo(10.36f, 12.53f)
                curveTo(12.1f, 10.59f, 13.34f, 8.36f, 14.07f, 6f)
                horizontalLineTo(17f)
                verticalLineTo(4f)
                horizontalLineTo(10f)
                verticalLineTo(2f)
                horizontalLineTo(8f)
                verticalLineTo(4f)
                horizontalLineTo(1f)
                verticalLineTo(5.99f)
                horizontalLineTo(12.17f)
                curveTo(11.5f, 7.92f, 10.44f, 9.75f, 9f, 11.35f)
                curveTo(8.07f, 10.32f, 7.3f, 9.19f, 6.69f, 8f)
                horizontalLineTo(4.69f)
                curveTo(5.42f, 9.63f, 6.42f, 11.17f, 7.67f, 12.56f)
                lineTo(2.58f, 17.58f)
                lineTo(4f, 19f)
                lineTo(9f, 14f)
                lineTo(12.11f, 17.11f)
                lineTo(12.87f, 15.07f)
                close()
                moveTo(18.5f, 10f)
                horizontalLineTo(16.5f)
                lineTo(12f, 22f)
                horizontalLineTo(14f)
                lineTo(15.12f, 19f)
                horizontalLineTo(19.87f)
                lineTo(21f, 22f)
                horizontalLineTo(23f)
                lineTo(18.5f, 10f)
                close()
                moveTo(15.88f, 17f)
                lineTo(17.5f, 12.67f)
                lineTo(19.12f, 17f)
                horizontalLineTo(15.88f)
                close()
            }
        }.also { _translate = it }

    private var _desktopWindows: ImageVector? = null
    val DesktopWindows: ImageVector
        get() = _desktopWindows ?: icon24("DesktopWindows") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(21f, 2f)
                horizontalLineTo(3f)
                curveTo(1.9f, 2f, 1f, 2.9f, 1f, 4f)
                verticalLineTo(16f)
                curveTo(1f, 17.1f, 1.9f, 18f, 3f, 18f)
                horizontalLineTo(10f)
                verticalLineTo(20f)
                horizontalLineTo(8f)
                verticalLineTo(22f)
                horizontalLineTo(16f)
                verticalLineTo(20f)
                horizontalLineTo(14f)
                verticalLineTo(18f)
                horizontalLineTo(21f)
                curveTo(22.1f, 18f, 23f, 17.1f, 23f, 16f)
                verticalLineTo(4f)
                curveTo(23f, 2.9f, 22.1f, 2f, 21f, 2f)
                close()
                moveTo(21f, 16f)
                horizontalLineTo(3f)
                verticalLineTo(4f)
                horizontalLineTo(21f)
                verticalLineTo(16f)
                close()
            }
        }.also { _desktopWindows = it }

    private var _key: ImageVector? = null
    val Key: ImageVector
        get() = _key ?: icon24("Key") {
            path(
                fill = SolidColor(Color.Black),
                pathFillType = PathFillType.EvenOdd,
            ) {
                moveTo(12.65f, 10f)
                curveTo(11.83f, 7.67f, 9.61f, 6f, 7f, 6f)
                curveTo(3.69f, 6f, 1f, 8.69f, 1f, 12f)
                curveTo(1f, 15.31f, 3.69f, 18f, 7f, 18f)
                curveTo(9.61f, 18f, 11.83f, 16.33f, 12.65f, 14f)
                horizontalLineTo(17f)
                verticalLineTo(17f)
                curveTo(17f, 17.55f, 17.45f, 18f, 18f, 18f)
                horizontalLineTo(20f)
                curveTo(20.55f, 18f, 21f, 17.55f, 21f, 17f)
                verticalLineTo(14f)
                horizontalLineTo(22f)
                curveTo(22.55f, 14f, 23f, 13.55f, 23f, 13f)
                verticalLineTo(11f)
                curveTo(23f, 10.45f, 22.55f, 10f, 22f, 10f)
                horizontalLineTo(12.65f)
                close()
                moveTo(7f, 14f)
                curveTo(5.9f, 14f, 5f, 13.1f, 5f, 12f)
                curveTo(5f, 10.9f, 5.9f, 10f, 7f, 10f)
                curveTo(8.1f, 10f, 9f, 10.9f, 9f, 12f)
                curveTo(9f, 13.1f, 8.1f, 14f, 7f, 14f)
                close()
            }
        }.also { _key = it }

    private var _deleteForever: ImageVector? = null
    val DeleteForever: ImageVector
        get() = _deleteForever ?: icon24("DeleteForever") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(6f, 19f)
                curveTo(6f, 20.1f, 6.9f, 21f, 8f, 21f)
                horizontalLineTo(16f)
                curveTo(17.1f, 21f, 18f, 20.1f, 18f, 19f)
                verticalLineTo(7f)
                horizontalLineTo(6f)
                verticalLineTo(19f)
                close()
                moveTo(8.46f, 11.88f)
                lineTo(9.87f, 10.47f)
                lineTo(12f, 12.59f)
                lineTo(14.12f, 10.47f)
                lineTo(15.53f, 11.88f)
                lineTo(13.41f, 14f)
                lineTo(15.53f, 16.12f)
                lineTo(14.12f, 17.53f)
                lineTo(12f, 15.41f)
                lineTo(9.88f, 17.53f)
                lineTo(8.47f, 16.12f)
                lineTo(10.59f, 14f)
                lineTo(8.46f, 11.88f)
                close()
                moveTo(15.5f, 4f)
                lineTo(14.5f, 3f)
                horizontalLineTo(9.5f)
                lineTo(8.5f, 4f)
                horizontalLineTo(5f)
                verticalLineTo(6f)
                horizontalLineTo(19f)
                verticalLineTo(4f)
                horizontalLineTo(15.5f)
                close()
            }
        }.also { _deleteForever = it }

    private var _bedtime: ImageVector? = null
    val Bedtime: ImageVector
        get() = _bedtime ?: icon24("Bedtime") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(12.34f, 2.02f)
                curveTo(6.59f, 1.82f, 2f, 6.42f, 2f, 12f)
                curveTo(2f, 17.52f, 6.48f, 22f, 12f, 22f)
                curveTo(15.71f, 22f, 18.94f, 19.97f, 20.67f, 16.97f)
                curveTo(20.99f, 16.41f, 20.55f, 15.73f, 19.91f, 15.81f)
                curveTo(14.58f, 16.49f, 10.03f, 12.1f, 10.67f, 6.72f)
                curveTo(10.85f, 5.21f, 11.43f, 3.82f, 12.31f, 2.67f)
                curveTo(12.64f, 2.24f, 12.88f, 2.04f, 12.34f, 2.02f)
                close()
            }
        }.also { _bedtime = it }

    private var _public: ImageVector? = null
    val Public: ImageVector
        get() = _public ?: icon24("Public") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(12f, 2f)
                curveTo(6.48f, 2f, 2f, 6.48f, 2f, 12f)
                curveTo(2f, 17.52f, 6.48f, 22f, 12f, 22f)
                curveTo(17.52f, 22f, 22f, 17.52f, 22f, 12f)
                curveTo(22f, 6.48f, 17.52f, 2f, 12f, 2f)
                close()
                moveTo(11f, 19.93f)
                curveTo(7.05f, 19.44f, 4f, 16.08f, 4f, 12f)
                curveTo(4f, 11.38f, 4.08f, 10.79f, 4.21f, 10.21f)
                lineTo(9f, 15f)
                verticalLineTo(16f)
                curveTo(9f, 17.1f, 9.9f, 18f, 11f, 18f)
                verticalLineTo(19.93f)
                close()
                moveTo(17.9f, 17.39f)
                curveTo(17.64f, 16.58f, 16.9f, 16f, 16f, 16f)
                horizontalLineTo(15f)
                verticalLineTo(13f)
                curveTo(15f, 12.45f, 14.55f, 12f, 14f, 12f)
                horizontalLineTo(8f)
                verticalLineTo(10f)
                horizontalLineTo(10f)
                curveTo(10.55f, 10f, 11f, 9.55f, 11f, 9f)
                verticalLineTo(7f)
                horizontalLineTo(13f)
                curveTo(14.1f, 7f, 15f, 6.1f, 15f, 5f)
                verticalLineTo(4.59f)
                curveTo(17.93f, 5.78f, 20f, 8.65f, 20f, 12f)
                curveTo(20f, 14.08f, 19.2f, 15.97f, 17.9f, 17.39f)
                close()
            }
        }.also { _public = it }

    private var _contentCopy: ImageVector? = null
    val ContentCopy: ImageVector
        get() = _contentCopy ?: icon24("ContentCopy") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(16f, 1f)
                horizontalLineTo(4f)
                curveTo(2.9f, 1f, 2f, 1.9f, 2f, 3f)
                verticalLineTo(17f)
                horizontalLineTo(4f)
                verticalLineTo(3f)
                horizontalLineTo(16f)
                verticalLineTo(1f)
                close()
                moveTo(19f, 5f)
                horizontalLineTo(8f)
                curveTo(6.9f, 5f, 6f, 5.9f, 6f, 7f)
                verticalLineTo(21f)
                curveTo(6f, 22.1f, 6.9f, 23f, 8f, 23f)
                horizontalLineTo(19f)
                curveTo(20.1f, 23f, 21f, 22.1f, 21f, 21f)
                verticalLineTo(7f)
                curveTo(21f, 5.9f, 20.1f, 5f, 19f, 5f)
                close()
                moveTo(19f, 21f)
                horizontalLineTo(8f)
                verticalLineTo(7f)
                horizontalLineTo(19f)
                verticalLineTo(21f)
                close()
            }
        }.also { _contentCopy = it }

    private var _visibility: ImageVector? = null
    val Visibility: ImageVector
        get() = _visibility ?: icon24("Visibility") {
            path(
                fill = SolidColor(Color.Black),
                pathFillType = PathFillType.EvenOdd,
            ) {
                moveTo(12f, 4.5f)
                curveTo(7f, 4.5f, 2.73f, 7.61f, 1f, 12f)
                curveTo(2.73f, 16.39f, 7f, 19.5f, 12f, 19.5f)
                curveTo(17f, 19.5f, 21.27f, 16.39f, 23f, 12f)
                curveTo(21.27f, 7.61f, 17f, 4.5f, 12f, 4.5f)
                close()
                moveTo(12f, 17f)
                curveTo(9.24f, 17f, 7f, 14.76f, 7f, 12f)
                curveTo(7f, 9.24f, 9.24f, 7f, 12f, 7f)
                curveTo(14.76f, 7f, 17f, 9.24f, 17f, 12f)
                curveTo(17f, 14.76f, 14.76f, 17f, 12f, 17f)
                close()
                moveTo(12f, 9f)
                curveTo(10.34f, 9f, 9f, 10.34f, 9f, 12f)
                curveTo(9f, 13.66f, 10.34f, 15f, 12f, 15f)
                curveTo(13.66f, 15f, 15f, 13.66f, 15f, 12f)
                curveTo(15f, 10.34f, 13.66f, 9f, 12f, 9f)
                close()
            }
        }.also { _visibility = it }

    private var _visibilityOff: ImageVector? = null
    val VisibilityOff: ImageVector
        get() = _visibilityOff ?: icon24("VisibilityOff") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(12f, 7f)
                curveTo(14.76f, 7f, 17f, 9.24f, 17f, 12f)
                curveTo(17f, 12.65f, 16.87f, 13.26f, 16.64f, 13.83f)
                lineTo(19.56f, 16.75f)
                curveTo(21.07f, 15.49f, 22.26f, 13.86f, 23f, 12f)
                curveTo(21.27f, 7.61f, 17f, 4.5f, 12f, 4.5f)
                curveTo(10.6f, 4.5f, 9.26f, 4.75f, 8.04f, 5.2f)
                lineTo(10.17f, 7.33f)
                curveTo(10.74f, 7.13f, 11.35f, 7f, 12f, 7f)
                close()
                moveTo(2f, 4.27f)
                lineTo(4.28f, 6.55f)
                lineTo(4.74f, 7.01f)
                curveTo(3.08f, 8.3f, 1.78f, 10.02f, 1f, 12f)
                curveTo(2.73f, 16.39f, 7f, 19.5f, 12f, 19.5f)
                curveTo(13.55f, 19.5f, 15.03f, 19.2f, 16.38f, 18.66f)
                lineTo(16.8f, 19.08f)
                lineTo(19.73f, 22f)
                lineTo(21f, 20.73f)
                lineTo(3.27f, 3f)
                lineTo(2f, 4.27f)
                close()
                moveTo(7.53f, 9.8f)
                lineTo(9.08f, 11.35f)
                curveTo(9.03f, 11.56f, 9f, 11.78f, 9f, 12f)
                curveTo(9f, 13.66f, 10.34f, 15f, 12f, 15f)
                curveTo(12.22f, 15f, 12.44f, 14.97f, 12.65f, 14.92f)
                lineTo(14.2f, 16.47f)
                curveTo(13.53f, 16.8f, 12.79f, 17f, 12f, 17f)
                curveTo(9.24f, 17f, 7f, 14.76f, 7f, 12f)
                curveTo(7f, 11.21f, 7.2f, 10.47f, 7.53f, 9.8f)
                close()
            }
        }.also { _visibilityOff = it }

    private var _autoFixHigh: ImageVector? = null
    val AutoFixHigh: ImageVector
        get() = _autoFixHigh ?: icon24("AutoFixHigh") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(7.5f, 5.6f)
                lineTo(10f, 7f)
                lineTo(8.6f, 4.5f)
                lineTo(10f, 2f)
                lineTo(7.5f, 3.4f)
                lineTo(5f, 2f)
                lineTo(6.4f, 4.5f)
                lineTo(5f, 7f)
                lineTo(7.5f, 5.6f)
                close()
                moveTo(19.5f, 15.4f)
                lineTo(17f, 14f)
                lineTo(18.4f, 16.5f)
                lineTo(17f, 19f)
                lineTo(19.5f, 17.6f)
                lineTo(22f, 19f)
                lineTo(20.6f, 16.5f)
                lineTo(22f, 14f)
                lineTo(19.5f, 15.4f)
                close()
                moveTo(22f, 2f)
                lineTo(19.5f, 3.4f)
                lineTo(17f, 2f)
                lineTo(18.4f, 4.5f)
                lineTo(17f, 7f)
                lineTo(19.5f, 5.6f)
                lineTo(22f, 7f)
                lineTo(20.6f, 4.5f)
                lineTo(22f, 2f)
                close()
                moveTo(14.37f, 7.29f)
                curveTo(13.98f, 6.9f, 13.35f, 6.9f, 12.96f, 7.29f)
                lineTo(2.29f, 17.96f)
                curveTo(1.9f, 18.35f, 1.9f, 18.98f, 2.29f, 19.37f)
                lineTo(4.63f, 21.71f)
                curveTo(5.02f, 22.1f, 5.65f, 22.1f, 6.04f, 21.71f)
                lineTo(16.71f, 11.04f)
                curveTo(17.1f, 10.65f, 17.1f, 10.02f, 16.71f, 9.63f)
                lineTo(14.37f, 7.29f)
                close()
                moveTo(13.34f, 12.78f)
                lineTo(11.22f, 10.66f)
                lineTo(13.66f, 8.22f)
                lineTo(15.78f, 10.34f)
                lineTo(13.34f, 12.78f)
                close()
            }
        }.also { _autoFixHigh = it }

    private var _download: ImageVector? = null
    val Download: ImageVector
        get() = _download ?: icon24("Download") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(5f, 20f)
                horizontalLineTo(19f)
                verticalLineTo(18f)
                horizontalLineTo(5f)
                verticalLineTo(20f)
                close()
                moveTo(19f, 9f)
                horizontalLineTo(15f)
                verticalLineTo(3f)
                horizontalLineTo(9f)
                verticalLineTo(9f)
                horizontalLineTo(5f)
                lineTo(12f, 16f)
                lineTo(19f, 9f)
                close()
            }
        }.also { _download = it }

    private var _googleLens: ImageVector? = null
    val GoogleLens: ImageVector
        get() = _googleLens ?: icon24("GoogleLens") {
            path(fill = SolidColor(Color.Black)) {
                // Top-left rounded bracket
                moveTo(3f, 9.5f)
                verticalLineTo(6.5f)
                curveTo(3f, 4.57f, 4.57f, 3f, 6.5f, 3f)
                horizontalLineTo(9.5f)
                verticalLineTo(5f)
                horizontalLineTo(6.5f)
                curveTo(5.67f, 5f, 5f, 5.67f, 5f, 6.5f)
                verticalLineTo(9.5f)
                close()
                // Top-right rounded bracket
                moveTo(14.5f, 3f)
                horizontalLineTo(17.5f)
                curveTo(19.43f, 3f, 21f, 4.57f, 21f, 6.5f)
                verticalLineTo(9.5f)
                horizontalLineTo(19f)
                verticalLineTo(6.5f)
                curveTo(19f, 5.67f, 18.33f, 5f, 17.5f, 5f)
                horizontalLineTo(14.5f)
                close()
                // Bottom-left rounded bracket
                moveTo(3f, 14.5f)
                horizontalLineTo(5f)
                verticalLineTo(17.5f)
                curveTo(5f, 18.33f, 5.67f, 19f, 6.5f, 19f)
                horizontalLineTo(9.5f)
                verticalLineTo(21f)
                horizontalLineTo(6.5f)
                curveTo(4.57f, 21f, 3f, 19.43f, 3f, 17.5f)
                close()
                // Center lens circle
                moveTo(12f, 8.8f)
                curveTo(13.77f, 8.8f, 15.2f, 10.23f, 15.2f, 12f)
                curveTo(15.2f, 13.77f, 13.77f, 15.2f, 12f, 15.2f)
                curveTo(10.23f, 15.2f, 8.8f, 13.77f, 8.8f, 12f)
                curveTo(8.8f, 10.23f, 10.23f, 8.8f, 12f, 8.8f)
                close()
                // Bottom-right Lens accent dot
                moveTo(18f, 16f)
                curveTo(19.1f, 16f, 20f, 16.9f, 20f, 18f)
                curveTo(20f, 19.1f, 19.1f, 20f, 18f, 20f)
                curveTo(16.9f, 20f, 16f, 19.1f, 16f, 18f)
                curveTo(16f, 16.9f, 16.9f, 16f, 18f, 16f)
                close()
            }
        }.also { _googleLens = it }

    private var _photoLibrary: ImageVector? = null
    val PhotoLibrary: ImageVector
        get() = _photoLibrary ?: icon24("PhotoLibrary") {
            path(fill = SolidColor(Color.Black)) {
                moveTo(22f, 16f)
                verticalLineTo(4f)
                curveTo(22f, 2.9f, 21.1f, 2f, 20f, 2f)
                horizontalLineTo(8f)
                curveTo(6.9f, 2f, 6f, 2.9f, 6f, 4f)
                verticalLineTo(16f)
                curveTo(6f, 17.1f, 6.9f, 18f, 8f, 18f)
                horizontalLineTo(20f)
                curveTo(21.1f, 18f, 22f, 17.1f, 22f, 16f)
                close()
                moveTo(11f, 12f)
                lineTo(13.03f, 14.71f)
                lineTo(16f, 11f)
                lineTo(20f, 16f)
                horizontalLineTo(8f)
                lineTo(11f, 12f)
                close()
                moveTo(2f, 6f)
                verticalLineTo(20f)
                curveTo(2f, 21.1f, 2.9f, 22f, 4f, 22f)
                horizontalLineTo(18f)
                verticalLineTo(20f)
                horizontalLineTo(4f)
                verticalLineTo(6f)
                horizontalLineTo(2f)
                close()
            }
        }.also { _photoLibrary = it }

    private var _photoCamera: ImageVector? = null
    val PhotoCamera: ImageVector
        get() = _photoCamera ?: icon24("PhotoCamera") {
            path(
                fill = SolidColor(Color.Black),
                pathFillType = PathFillType.EvenOdd,
            ) {
                moveTo(9f, 2f)
                lineTo(7.17f, 4f)
                horizontalLineTo(4f)
                curveTo(2.9f, 4f, 2f, 4.9f, 2f, 6f)
                verticalLineTo(18f)
                curveTo(2f, 19.1f, 2.9f, 20f, 4f, 20f)
                horizontalLineTo(20f)
                curveTo(21.1f, 20f, 22f, 19.1f, 22f, 18f)
                verticalLineTo(6f)
                curveTo(22f, 4.9f, 21.1f, 4f, 20f, 4f)
                horizontalLineTo(16.83f)
                lineTo(15f, 2f)
                horizontalLineTo(9f)
                close()
                moveTo(12f, 17f)
                curveTo(9.24f, 17f, 7f, 14.76f, 7f, 12f)
                curveTo(7f, 9.24f, 9.24f, 7f, 12f, 7f)
                curveTo(14.76f, 7f, 17f, 9.24f, 17f, 12f)
                curveTo(17f, 14.76f, 14.76f, 17f, 12f, 17f)
                close()
                moveTo(12f, 9f)
                curveTo(10.34f, 9f, 9f, 10.34f, 9f, 12f)
                curveTo(9f, 13.66f, 10.34f, 15f, 12f, 15f)
                curveTo(13.66f, 15f, 15f, 13.66f, 15f, 12f)
                curveTo(15f, 10.34f, 13.66f, 9f, 12f, 9f)
                close()
            }
        }.also { _photoCamera = it }
}

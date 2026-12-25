package com.littlechrome.browser.ui

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.TotalCaptureResult
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.ImageReader
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.provider.Settings
import android.util.Size
import android.view.Surface
import android.view.TextureView
import android.view.ViewGroup
import android.view.WindowManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.LifecycleOwner
import com.littlechrome.browser.engine.LensUploader
import java.util.concurrent.Executor
import kotlin.math.abs

@Composable
fun LensCaptureOverlay(
    onImageCaptured: (ByteArray) -> Unit,
    onPickFromGallery: () -> Unit,
    onFallbackTakePicture: () -> Unit,
    onDismiss: () -> Unit,
    reopenPreviewTick: Int = 0,
) {
    val context = LocalContext.current
    val lifecycleOwner = remember(context) { context.findLifecycleOwner() }
    val latestOnImageCaptured by rememberUpdatedState(onImageCaptured)
    val latestOnDismiss by rememberUpdatedState(onDismiss)

    var hasCameraPermission by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
                PackageManager.PERMISSION_GRANTED
        )
    }
    var permissionRequestedOnce by remember { mutableStateOf(false) }
    var permissionDenied by remember { mutableStateOf(false) }
    var cameraErrorMessage by remember { mutableStateOf<String?>(null) }
    var isCapturing by remember { mutableStateOf(false) }
    var textureViewRef by remember { mutableStateOf<TextureView?>(null) }

    val controller = remember(context) {
        Camera2PreviewController(
            context = context.applicationContext,
            onCaptured = { bytes ->
                isCapturing = false
                if (bytes != null) {
                    latestOnImageCaptured(bytes)
                } else {
                    cameraErrorMessage = "Не удалось обработать снимок"
                }
            },
            onError = { message ->
                isCapturing = false
                cameraErrorMessage = message
            },
        )
    }

    val permissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        hasCameraPermission = granted
        permissionDenied = !granted
        if (granted) {
            cameraErrorMessage = null
            val tv = textureViewRef
            if (tv != null && tv.isAvailable && tv.width > 0 && tv.height > 0) {
                controller.open(tv, tv.width, tv.height)
            }
        }
    }

    LaunchedEffect(Unit) {
        if (!hasCameraPermission && !permissionRequestedOnce) {
            permissionRequestedOnce = true
            permissionLauncher.launch(Manifest.permission.CAMERA)
        }
    }

    LaunchedEffect(reopenPreviewTick) {
        if (reopenPreviewTick > 0 && hasCameraPermission && cameraErrorMessage == null) {
            val tv = textureViewRef
            if (tv != null && tv.isAvailable && tv.width > 0 && tv.height > 0) {
                controller.open(tv, tv.width, tv.height)
            }
        }
    }

    DisposableEffect(lifecycleOwner, controller) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> {
                    val granted = ContextCompat.checkSelfPermission(
                        context,
                        Manifest.permission.CAMERA,
                    ) == PackageManager.PERMISSION_GRANTED
                    hasCameraPermission = granted
                    if (granted) {
                        permissionDenied = false
                        val tv = textureViewRef
                        if (tv != null && tv.isAvailable && tv.width > 0 && tv.height > 0 && cameraErrorMessage == null) {
                            controller.open(tv, tv.width, tv.height)
                        }
                    }
                }
                Lifecycle.Event.ON_PAUSE,
                Lifecycle.Event.ON_STOP -> {
                    isCapturing = false
                    controller.close()
                }
                else -> Unit
            }
        }
        lifecycleOwner?.lifecycle?.addObserver(observer)
        onDispose {
            lifecycleOwner?.lifecycle?.removeObserver(observer)
            controller.dispose()
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color(0xFF0A0B0D))
            .statusBarsPadding()
            .navigationBarsPadding(),
    ) {
        // Camera viewfinder or fallback state
        if (hasCameraPermission && cameraErrorMessage == null) {
            AndroidView(
                factory = { ctx ->
                    TextureView(ctx).apply {
                        layoutParams = ViewGroup.LayoutParams(
                            ViewGroup.LayoutParams.MATCH_PARENT,
                            ViewGroup.LayoutParams.MATCH_PARENT,
                        )
                        surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                            override fun onSurfaceTextureAvailable(
                                surface: SurfaceTexture,
                                width: Int,
                                height: Int,
                            ) {
                                controller.open(this@apply, width, height)
                            }

                            override fun onSurfaceTextureSizeChanged(
                                surface: SurfaceTexture,
                                width: Int,
                                height: Int,
                            ) {
                                controller.updateTransform(this@apply, width, height)
                            }

                            override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
                                controller.close()
                                return true
                            }

                            override fun onSurfaceTextureUpdated(surface: SurfaceTexture) = Unit
                        }
                    }.also { textureViewRef = it }
                },
                update = { tv ->
                    if (textureViewRef !== tv) {
                        textureViewRef = tv
                    }
                },
                modifier = Modifier.fillMaxSize(),
            )

            // Subtle viewfinder brackets overlay
            LensViewfinderReticle(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(horizontal = 40.dp, vertical = 128.dp),
            )
        } else {
            // Permission denied OR camera unavailable fallback
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(horizontal = 28.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Icon(
                    imageVector = LittleChromeIcons.GoogleLens,
                    contentDescription = null,
                    tint = Color(0xFFE8EAED),
                    modifier = Modifier.size(48.dp),
                )
                Spacer(Modifier.height(16.dp))
                Text(
                    text = if (!hasCameraPermission) {
                        "Нужен доступ к камере"
                    } else {
                        cameraErrorMessage ?: "Камера недоступна"
                    },
                    color = Color.White,
                    fontSize = 18.sp,
                    fontWeight = FontWeight.SemiBold,
                    textAlign = TextAlign.Center,
                )
                Spacer(Modifier.height(8.dp))
                Text(
                    text = if (!hasCameraPermission) {
                        "Разрешите доступ к камере для поиска по фото или выберите изображение из галереи."
                    } else {
                        "Вы можете выбрать готовое фото из галереи или использовать системную камеру."
                    },
                    color = Color(0xFFBDC1C6),
                    fontSize = 14.sp,
                    textAlign = TextAlign.Center,
                )
                Spacer(Modifier.height(22.dp))

                if (!hasCameraPermission) {
                    Button(
                        onClick = {
                            val intent = Intent(
                                Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                Uri.fromParts("package", context.packageName, null),
                            ).apply {
                                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                            }
                            runCatching { context.startActivity(intent) }
                        },
                        shape = RoundedCornerShape(24.dp),
                    ) {
                        Text("Открыть настройки")
                    }
                    Spacer(Modifier.height(10.dp))
                    OutlinedButton(
                        onClick = {
                            controller.close()
                            onPickFromGallery()
                        },
                        shape = RoundedCornerShape(24.dp),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = Color.White),
                    ) {
                        Icon(
                            imageVector = LittleChromeIcons.PhotoLibrary,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(Modifier.width(8.dp))
                        Text("Выбрать из галереи")
                    }
                } else {
                    Button(
                        onClick = {
                            controller.close()
                            onPickFromGallery()
                        },
                        shape = RoundedCornerShape(24.dp),
                    ) {
                        Icon(
                            imageVector = LittleChromeIcons.PhotoLibrary,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(Modifier.width(8.dp))
                        Text("Выбрать из галереи")
                    }
                    Spacer(Modifier.height(10.dp))
                    OutlinedButton(
                        onClick = {
                            controller.close()
                            onFallbackTakePicture()
                        },
                        shape = RoundedCornerShape(24.dp),
                        colors = ButtonDefaults.outlinedButtonColors(contentColor = Color.White),
                    ) {
                        Icon(
                            imageVector = LittleChromeIcons.PhotoCamera,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(Modifier.width(8.dp))
                        Text("Системная камера")
                    }
                }
            }
        }

        // Top bar
        Row(
            modifier = Modifier
                .align(Alignment.TopCenter)
                .fillMaxWidth()
                .background(Color.Black.copy(alpha = 0.35f))
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(
                onClick = {
                    controller.close()
                    latestOnDismiss()
                },
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = "Закрыть",
                    tint = Color.White,
                )
            }
            Spacer(Modifier.width(8.dp))
            Text(
                text = "Google Объектив",
                color = Color.White,
                fontSize = 17.sp,
                fontWeight = FontWeight.Medium,
            )
        }

        // Bottom controls (Gallery · Shutter · System Camera)
        if (hasCameraPermission && cameraErrorMessage == null) {
            Row(
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .background(Color.Black.copy(alpha = 0.45f))
                    .padding(horizontal = 24.dp, vertical = 22.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    modifier = Modifier
                        .clip(RoundedCornerShape(12.dp))
                        .clickable(enabled = !isCapturing) {
                            controller.close()
                            onPickFromGallery()
                        }
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                ) {
                    Icon(
                        imageVector = LittleChromeIcons.PhotoLibrary,
                        contentDescription = "Галерея",
                        tint = Color.White,
                        modifier = Modifier.size(26.dp),
                    )
                    Spacer(Modifier.height(4.dp))
                    Text(
                        text = "Галерея",
                        color = Color.White,
                        fontSize = 11.sp,
                    )
                }

                // Shutter button
                Box(
                    modifier = Modifier
                        .size(72.dp)
                        .clip(CircleShape)
                        .border(3.dp, Color.White, CircleShape)
                        .clickable(enabled = !isCapturing) {
                            isCapturing = true
                            controller.captureStillPicture(textureViewRef)
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    if (isCapturing) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(32.dp),
                            strokeWidth = 3.dp,
                            color = Color.White,
                        )
                    } else {
                        Box(
                            modifier = Modifier
                                .size(56.dp)
                                .clip(CircleShape)
                                .background(Color.White),
                        )
                    }
                }

                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    modifier = Modifier
                        .clip(RoundedCornerShape(12.dp))
                        .clickable(enabled = !isCapturing) {
                            controller.close()
                            onFallbackTakePicture()
                        }
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                ) {
                    Icon(
                        imageVector = LittleChromeIcons.PhotoCamera,
                        contentDescription = "Системная камера",
                        tint = Color.White,
                        modifier = Modifier.size(26.dp),
                    )
                    Spacer(Modifier.height(4.dp))
                    Text(
                        text = "Камера",
                        color = Color.White,
                        fontSize = 11.sp,
                    )
                }
            }
        }
    }
}

@Composable
private fun LensViewfinderReticle(modifier: Modifier = Modifier) {
    Canvas(modifier = modifier) {
        val bracketLen = minOf(size.width, size.height) * 0.14f
        val stroke = Stroke(width = 3.dp.toPx(), cap = StrokeCap.Round)
        val radius = 16.dp.toPx()
        val color = Color.White.copy(alpha = 0.72f)
        val w = size.width
        val h = size.height

        // Top-left
        drawPath(
            path = Path().apply {
                moveTo(0f, bracketLen)
                lineTo(0f, radius)
                arcTo(
                    rect = Rect(0f, 0f, radius * 2f, radius * 2f),
                    startAngleDegrees = 180f,
                    sweepAngleDegrees = 90f,
                    forceMoveTo = false,
                )
                lineTo(bracketLen, 0f)
            },
            color = color,
            style = stroke,
        )
        // Top-right
        drawPath(
            path = Path().apply {
                moveTo(w - bracketLen, 0f)
                lineTo(w - radius, 0f)
                arcTo(
                    rect = Rect(w - radius * 2f, 0f, w, radius * 2f),
                    startAngleDegrees = 270f,
                    sweepAngleDegrees = 90f,
                    forceMoveTo = false,
                )
                lineTo(w, bracketLen)
            },
            color = color,
            style = stroke,
        )
        // Bottom-left
        drawPath(
            path = Path().apply {
                moveTo(0f, h - bracketLen)
                lineTo(0f, h - radius)
                arcTo(
                    rect = Rect(0f, h - radius * 2f, radius * 2f, h),
                    startAngleDegrees = 180f,
                    sweepAngleDegrees = -90f,
                    forceMoveTo = false,
                )
                lineTo(bracketLen, h)
            },
            color = color,
            style = stroke,
        )
        // Bottom-right
        drawPath(
            path = Path().apply {
                moveTo(w - bracketLen, h)
                lineTo(w - radius, h)
                arcTo(
                    rect = Rect(w - radius * 2f, h - radius * 2f, w, h),
                    startAngleDegrees = 90f,
                    sweepAngleDegrees = -90f,
                    forceMoveTo = false,
                )
                lineTo(w, h - bracketLen)
            },
            color = color,
            style = stroke,
        )

        // Subtle center focus hint
        drawRoundRect(
            color = color.copy(alpha = 0.25f),
            topLeft = Offset(w / 2f - 18.dp.toPx(), h / 2f - 18.dp.toPx()),
            size = androidx.compose.ui.geometry.Size(36.dp.toPx(), 36.dp.toPx()),
            cornerRadius = CornerRadius(10.dp.toPx(), 10.dp.toPx()),
            style = Stroke(width = 1.5.dp.toPx()),
        )
    }
}

private class Camera2PreviewController(
    private val context: Context,
    private val onCaptured: (ByteArray?) -> Unit,
    private val onError: (String) -> Unit,
) {
    private val lock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())
    private val cameraManager = context.getSystemService(Context.CAMERA_SERVICE) as? CameraManager

    private var backgroundThread: HandlerThread? = null
    private var backgroundHandler: Handler? = null
    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var imageReader: ImageReader? = null
    private var previewSurface: Surface? = null

    private var previewSize: Size = Size(1280, 720)
    private var sensorOrientation: Int = 90
    private var isFrontCamera: Boolean = false
    private var lastDisplayRotation: Int = Surface.ROTATION_0
    private var isOpening: Boolean = false
    private var isDisposed: Boolean = false

    @SuppressLint("MissingPermission")
    fun open(textureView: TextureView, viewWidth: Int, viewHeight: Int) {
        synchronized(lock) {
            if (isDisposed || isOpening || cameraDevice != null) return
            if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) !=
                PackageManager.PERMISSION_GRANTED
            ) {
                return
            }
            val mgr = cameraManager
            if (mgr == null) {
                mainHandler.post { onError("Камера не поддерживается на этом устройстве") }
                return
            }
            isOpening = true
            startBackgroundThreadLocked()
            val handler = backgroundHandler

            try {
                val selectedId = selectCameraId(mgr)
                if (selectedId == null) {
                    isOpening = false
                    stopBackgroundThreadLocked()
                    mainHandler.post { onError("Камера не найдена") }
                    return
                }
                val chars = mgr.getCameraCharacteristics(selectedId)
                sensorOrientation = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
                isFrontCamera =
                    chars.get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_FRONT

                val map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
                val previewChoices: List<Size> =
                    map?.getOutputSizes(SurfaceTexture::class.java)?.filterNotNull().orEmpty()
                val jpegChoices: List<Size> =
                    map?.getOutputSizes(ImageFormat.JPEG)?.filterNotNull().orEmpty()

                previewSize = chooseOptimalSize(previewChoices, maxLongSide = 1920, targetW = viewWidth, targetH = viewHeight)
                val stillSize = chooseStillJpegSize(jpegChoices)

                mainHandler.post {
                    updateTransform(textureView, viewWidth, viewHeight)
                }

                val reader = ImageReader.newInstance(
                    stillSize.width,
                    stillSize.height,
                    ImageFormat.JPEG,
                    2,
                ).apply {
                    setOnImageAvailableListener({ ir ->
                        val active = synchronized(lock) {
                            !isDisposed && imageReader === ir
                        }
                        if (!active) return@setOnImageAvailableListener

                        val rawBytes = runCatching {
                            ir.acquireLatestImage()?.use { img ->
                                val buf = img.planes.firstOrNull()?.buffer ?: return@use null
                                ByteArray(buf.remaining()).also { buf.get(it) }
                            }
                        }.getOrNull()

                        if (rawBytes == null) {
                            mainHandler.post {
                                val stillActive = synchronized(lock) {
                                    !isDisposed && imageReader === ir
                                }
                                if (stillActive) {
                                    onCaptured(null)
                                }
                            }
                            return@setOnImageAvailableListener
                        }

                        val stillActiveBeforeDecode = synchronized(lock) {
                            !isDisposed && imageReader === ir
                        }
                        if (!stillActiveBeforeDecode) return@setOnImageAvailableListener

                        val processed = LensUploader.downscaleJpegBytes(rawBytes)
                        mainHandler.post {
                            val stillActive = synchronized(lock) {
                                !isDisposed && imageReader === ir
                            }
                            if (stillActive) {
                                onCaptured(processed)
                            }
                        }
                    }, handler)
                }
                imageReader = reader

                mgr.openCamera(
                    selectedId,
                    object : CameraDevice.StateCallback() {
                        override fun onOpened(camera: CameraDevice) {
                            val surfaceTexture = textureView.surfaceTexture
                            synchronized(lock) {
                                if (isDisposed ||
                                    !isOpening ||
                                    imageReader !== reader ||
                                    backgroundHandler == null ||
                                    surfaceTexture == null
                                ) {
                                    runCatching { camera.close() }
                                    return
                                }
                                isOpening = false
                                cameraDevice = camera
                                createPreviewSessionLocked(camera, surfaceTexture, reader)
                            }
                        }

                        override fun onDisconnected(camera: CameraDevice) {
                            val shouldNotify: Boolean
                            synchronized(lock) {
                                shouldNotify = !isDisposed && (imageReader === reader || cameraDevice === camera)
                                if (cameraDevice !== camera) {
                                    runCatching { camera.close() }
                                }
                                if (imageReader === reader || cameraDevice === camera) {
                                    closeInternalLocked()
                                }
                            }
                            if (shouldNotify) {
                                mainHandler.post {
                                    onError("Камера была отключена")
                                }
                            }
                        }

                        override fun onError(camera: CameraDevice, error: Int) {
                            val shouldNotify: Boolean
                            synchronized(lock) {
                                shouldNotify = !isDisposed && (imageReader === reader || cameraDevice === camera)
                                if (cameraDevice !== camera) {
                                    runCatching { camera.close() }
                                }
                                if (imageReader === reader || cameraDevice === camera) {
                                    closeInternalLocked()
                                }
                            }
                            if (shouldNotify) {
                                mainHandler.post {
                                    onError("Ошибка запуска камеры (код $error)")
                                }
                            }
                        }
                    },
                    handler,
                )
            } catch (e: SecurityException) {
                isOpening = false
                closeInternalLocked()
                mainHandler.post { onError("Нет разрешения на камеру") }
            } catch (e: CameraAccessException) {
                isOpening = false
                closeInternalLocked()
                mainHandler.post { onError("Камера занята или недоступна") }
            } catch (e: Exception) {
                isOpening = false
                closeInternalLocked()
                mainHandler.post { onError("Не удалось открыть камеру") }
            }
        }
    }

    fun updateTransform(textureView: TextureView, viewWidth: Int, viewHeight: Int) {
        if (viewWidth <= 0 || viewHeight <= 0) return
        val displayRotation = getDisplayRotation(textureView.context)
        lastDisplayRotation = displayRotation
        val matrix = Matrix()
        val viewRect = RectF(0f, 0f, viewWidth.toFloat(), viewHeight.toFloat())
        val centerX = viewRect.centerX()
        val centerY = viewRect.centerY()

        if (displayRotation == Surface.ROTATION_90 || displayRotation == Surface.ROTATION_270) {
            val bufferRect = RectF(0f, 0f, previewSize.height.toFloat(), previewSize.width.toFloat())
            bufferRect.offset(centerX - bufferRect.centerX(), centerY - bufferRect.centerY())
            matrix.setRectToRect(viewRect, bufferRect, Matrix.ScaleToFit.FILL)
            val scale = maxOf(
                viewHeight.toFloat() / previewSize.height.toFloat(),
                viewWidth.toFloat() / previewSize.width.toFloat(),
            )
            matrix.postScale(scale, scale, centerX, centerY)
            matrix.postRotate((90 * (displayRotation - 2)).toFloat(), centerX, centerY)
        } else {
            val swapped = sensorOrientation == 90 || sensorOrientation == 270
            val rotatedW = (if (swapped) previewSize.height else previewSize.width).toFloat()
            val rotatedH = (if (swapped) previewSize.width else previewSize.height).toFloat()
            val scale = maxOf(viewWidth.toFloat() / rotatedW, viewHeight.toFloat() / rotatedH)
            val targetW = rotatedW * scale
            val targetH = rotatedH * scale
            matrix.setScale(targetW / viewWidth.toFloat(), targetH / viewHeight.toFloat(), centerX, centerY)
            if (displayRotation == Surface.ROTATION_180) {
                matrix.postRotate(180f, centerX, centerY)
            }
        }

        textureView.setTransform(matrix)
    }

    fun captureStillPicture(textureView: TextureView?) {
        val displayRotation = textureView?.let { getDisplayRotation(it.context) } ?: lastDisplayRotation
        synchronized(lock) {
            val device = cameraDevice
            val session = captureSession
            val reader = imageReader
            val handler = backgroundHandler
            if (device == null || session == null || reader == null || handler == null) {
                mainHandler.post { onCaptured(null) }
                return
            }

            try {
                val builder = device.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE).apply {
                    addTarget(reader.surface)
                    set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                    set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                    set(CaptureRequest.JPEG_ORIENTATION, computeJpegOrientation(displayRotation))
                }
                session.capture(
                    builder.build(),
                    object : CameraCaptureSession.CaptureCallback() {
                        override fun onCaptureCompleted(
                            session: CameraCaptureSession,
                            request: CaptureRequest,
                            result: TotalCaptureResult,
                        ) = Unit

                        override fun onCaptureFailed(
                            session: CameraCaptureSession,
                            request: CaptureRequest,
                            failure: android.hardware.camera2.CaptureFailure,
                        ) {
                            mainHandler.post {
                                if (!isDisposed) {
                                    onCaptured(null)
                                }
                            }
                        }
                    },
                    handler,
                )
            } catch (_: Exception) {
                mainHandler.post { onCaptured(null) }
            }
        }
    }

    fun close() {
        synchronized(lock) {
            closeInternalLocked()
        }
    }

    fun dispose() {
        synchronized(lock) {
            isDisposed = true
            closeInternalLocked()
        }
    }

    private fun createPreviewSessionLocked(
        camera: CameraDevice,
        surfaceTexture: SurfaceTexture,
        reader: ImageReader,
    ) {
        val handler = backgroundHandler ?: return
        try {
            surfaceTexture.setDefaultBufferSize(previewSize.width, previewSize.height)
            val surface = Surface(surfaceTexture)
            previewSurface = surface

            val stateCallback = object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) {
                    synchronized(lock) {
                        if (isDisposed || cameraDevice !== camera) {
                            runCatching { session.close() }
                            return
                        }
                        captureSession = session
                        try {
                            val req = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                                addTarget(surface)
                                set(
                                    CaptureRequest.CONTROL_AF_MODE,
                                    CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE,
                                )
                                set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                            }.build()
                            session.setRepeatingRequest(req, null, handler)
                        } catch (_: Exception) {
                            mainHandler.post { onError("Не удалось запустить превью камеры") }
                        }
                    }
                }

                override fun onConfigureFailed(session: CameraCaptureSession) {
                    runCatching { session.close() }
                    mainHandler.post { onError("Не удалось настроить камеру") }
                }
            }

            val targets = listOf(surface, reader.surface)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                val outputs = targets.map { OutputConfiguration(it) }
                val config = SessionConfiguration(
                    SessionConfiguration.SESSION_REGULAR,
                    outputs,
                    Executor { runnable -> handler.post(runnable) },
                    stateCallback,
                )
                camera.createCaptureSession(config)
            } else {
                @Suppress("DEPRECATION")
                camera.createCaptureSession(targets, stateCallback, handler)
            }
        } catch (_: Exception) {
            closeInternalLocked()
            mainHandler.post { onError("Не удалось создать сессию камеры") }
        }
    }

    private fun closeInternalLocked() {
        isOpening = false
        runCatching { captureSession?.stopRepeating() }
        runCatching { captureSession?.close() }
        captureSession = null

        runCatching { cameraDevice?.close() }
        cameraDevice = null

        runCatching { imageReader?.close() }
        imageReader = null

        runCatching { previewSurface?.release() }
        previewSurface = null

        stopBackgroundThreadLocked()
    }

    private fun startBackgroundThreadLocked() {
        if (backgroundThread != null) return
        val thread = HandlerThread("LittleChromeLensCamera").apply { start() }
        backgroundThread = thread
        backgroundHandler = Handler(thread.looper)
    }

    private fun stopBackgroundThreadLocked() {
        val thread = backgroundThread ?: return
        backgroundThread = null
        backgroundHandler = null
        runCatching { thread.quitSafely() }
    }

    private fun selectCameraId(mgr: CameraManager): String? {
        val ids = mgr.cameraIdList
        if (ids.isEmpty()) return null
        for (id in ids) {
            val facing = runCatching {
                mgr.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING)
            }.getOrNull()
            if (facing == CameraCharacteristics.LENS_FACING_BACK) {
                return id
            }
        }
        return ids.firstOrNull()
    }

    private fun chooseOptimalSize(
        choices: List<Size>,
        maxLongSide: Int,
        targetW: Int,
        targetH: Int,
    ): Size {
        if (choices.isEmpty()) return Size(1280, 720)
        val filtered = choices.filter { maxOf(it.width, it.height) <= maxLongSide }
        val pool = if (filtered.isNotEmpty()) filtered else choices
        val desiredRatio = if (targetW > 0 && targetH > 0) {
            maxOf(targetW, targetH).toFloat() / minOf(targetW, targetH).toFloat()
        } else {
            16f / 9f
        }
        return pool.minWithOrNull(
            compareBy<Size>(
                { abs((maxOf(it.width, it.height).toFloat() / minOf(it.width, it.height).toFloat()) - desiredRatio) },
                { -it.width * it.height },
            )
        ) ?: pool.first()
    }

    private fun chooseStillJpegSize(choices: List<Size>): Size {
        if (choices.isEmpty()) return Size(1280, 960)
        // Prefer resolution around 1280..2048px on the long side to keep memory and upload latency low.
        val ideal = choices
            .filter { maxOf(it.width, it.height) in 1280..2048 }
            .maxByOrNull { it.width * it.height }
        if (ideal != null) return ideal

        val capped = choices
            .filter { maxOf(it.width, it.height) <= 2560 }
            .maxByOrNull { it.width * it.height }
        return capped ?: choices.minByOrNull { it.width * it.height } ?: choices.first()
    }

    private fun computeJpegOrientation(displayRotation: Int): Int {
        val deviceDegrees = when (displayRotation) {
            Surface.ROTATION_0 -> 0
            Surface.ROTATION_90 -> 90
            Surface.ROTATION_180 -> 180
            Surface.ROTATION_270 -> 270
            else -> 0
        }
        return if (isFrontCamera) {
            (sensorOrientation + deviceDegrees) % 360
        } else {
            (sensorOrientation - deviceDegrees + 360) % 360
        }
    }

    private fun getDisplayRotation(ctx: Context): Int {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            runCatching { ctx.display.rotation }
                .getOrNull()
                ?.let { return it }
        }
        val wm = ctx.getSystemService(Context.WINDOW_SERVICE) as? WindowManager ?: return Surface.ROTATION_0
        @Suppress("DEPRECATION")
        return runCatching { wm.defaultDisplay.rotation }.getOrDefault(Surface.ROTATION_0)
    }
}

private tailrec fun Context.findLifecycleOwner(): LifecycleOwner? = when (this) {
    is LifecycleOwner -> this
    is ContextWrapper -> baseContext.findLifecycleOwner()
    else -> null
}

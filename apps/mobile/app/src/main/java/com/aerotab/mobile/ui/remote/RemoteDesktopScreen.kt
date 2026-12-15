package com.aerotab.mobile.ui.remote

import android.content.ClipData
import android.content.ClipboardManager
import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.FitScreen
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.aerotab.mobile.data.AppGraph
import kotlin.math.min
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.MobileRemoteSession
import uniffi.aerotab_mobile_ffi.ProfileSummary
import uniffi.aerotab_mobile_ffi.RemoteDesktopCallback

private class FramebufferHolder {
    private val lock = Any()
    private var bitmap: Bitmap = Bitmap.createBitmap(1280, 800, Bitmap.Config.ARGB_8888)
    private var pixelScratch = IntArray(0)
    var width: Int = 1280
        private set
    var height: Int = 800
        private set

    fun resize(w: Int, h: Int) {
        val nw = w.coerceIn(1, 3840)
        val nh = h.coerceIn(1, 2160)
        synchronized(lock) {
            if (nw == width && nh == height) return
            width = nw
            height = nh
            bitmap = Bitmap.createBitmap(nw, nh, Bitmap.Config.ARGB_8888)
        }
    }

    fun applyRect(x: Int, y: Int, w: Int, h: Int, rgba: ByteArray) {
        if (w <= 0 || h <= 0) return
        val pixelCount = w * h
        if (rgba.size < pixelCount * 4) return
        synchronized(lock) {
            if (x + w > width || y + h > height) {
                val nextW = maxOf(width, x + w).coerceAtMost(3840)
                val nextH = maxOf(height, y + h).coerceAtMost(2160)
                val resized = Bitmap.createBitmap(nextW, nextH, Bitmap.Config.ARGB_8888)
                val canvas = android.graphics.Canvas(resized)
                canvas.drawBitmap(bitmap, 0f, 0f, null)
                bitmap = resized
                width = nextW
                height = nextH
            }
            if (pixelScratch.size < pixelCount) {
                pixelScratch = IntArray(pixelCount)
            }
            var bi = 0
            for (i in 0 until pixelCount) {
                val r = rgba[bi].toInt() and 0xff
                val g = rgba[bi + 1].toInt() and 0xff
                val b = rgba[bi + 2].toInt() and 0xff
                pixelScratch[i] = (0xff shl 24) or (r shl 16) or (g shl 8) or b
                bi += 4
            }
            val safeW = min(w, width - x)
            val safeH = min(h, height - y)
            if (safeW > 0 && safeH > 0) {
                bitmap.setPixels(pixelScratch, 0, w, x, y, safeW, safeH)
            }
        }
    }

    fun snapshot(): Bitmap = synchronized(lock) { bitmap }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RemoteDesktopScreen(
    graph: AppGraph,
    profileId: String,
    onBack: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val fb = remember { FramebufferHolder() }

    var profile by remember { mutableStateOf<ProfileSummary?>(null) }
    var session by remember { mutableStateOf<MobileRemoteSession?>(null) }
    var stage by remember { mutableStateOf("connecting") }
    var statusMessage by remember { mutableStateOf<String?>(null) }
    var certSha256 by remember { mutableStateOf<String?>(null) }
    var frameRev by remember { mutableIntStateOf(0) }
    var fbW by remember { mutableIntStateOf(1280) }
    var fbH by remember { mutableIntStateOf(800) }
    var viewportSize by remember { mutableStateOf(IntSize(1, 1)) }
    var zoom by remember { mutableFloatStateOf(1f) }
    var pan by remember { mutableStateOf(Offset.Zero) }
    var showKeyboardBar by remember { mutableStateOf(false) }
    var textInput by remember { mutableStateOf("") }
    var tempPassword by remember { mutableStateOf("") }
    var connectNonce by remember { mutableIntStateOf(0) }
    var overrideIgnoreCert by remember { mutableStateOf<Boolean?>(null) }

    fun mapTouchToRemote(pos: Offset): Pair<Int, Int>? {
        val vw = viewportSize.width.toFloat()
        val vh = viewportSize.height.toFloat()
        if (vw <= 0f || vh <= 0f || fbW <= 0 || fbH <= 0) return null
        val baseScale = min(vw / fbW.toFloat(), vh / fbH.toFloat())
        val drawW = fbW * baseScale * zoom
        val drawH = fbH * baseScale * zoom
        val left = (vw - drawW) / 2f + pan.x
        val top = (vh - drawH) / 2f + pan.y
        val rx = (((pos.x - left) / drawW) * fbW).roundToInt().coerceIn(0, fbW - 1)
        val ry = (((pos.y - top) / drawH) * fbH).roundToInt().coerceIn(0, fbH - 1)
        return rx to ry
    }

    fun sendSpecialKey(rdpScancode: UInt, vncKeysym: UInt, flags: UByte = 0u) {
        val s = session ?: return
        val code = if (s.protocol() == "rdp") rdpScancode else vncKeysym
        s.sendKey(true, code, 0u, flags)
        s.sendKey(false, code, 0u, flags)
    }

    LaunchedEffect(profileId, connectNonce) {
        session?.disconnect()
        session = null
        stage = "connecting"
        statusMessage = null
        certSha256 = null

        val loaded = withContext(Dispatchers.IO) {
            runCatching { graph.core.listProfiles().firstOrNull { it.id == profileId } }.getOrNull()
        }
        profile = loaded

        val cb = object : RemoteDesktopCallback {
            override fun onFrameRgba(x: UInt, y: UInt, width: UInt, height: UInt, rgba: ByteArray) {
                fb.applyRect(x.toInt(), y.toInt(), width.toInt(), height.toInt(), rgba)
                fbW = fb.width
                fbH = fb.height
                frameRev += 1
            }

            override fun onResize(width: UInt, height: UInt) {
                fb.resize(width.toInt(), height.toInt())
                fbW = fb.width
                fbH = fb.height
                frameRev += 1
            }

            override fun onStatus(nextStage: String, message: String?, nextCertSha256: String?) {
                scope.launch(Dispatchers.Main) {
                    stage = nextStage
                    if (!message.isNullOrBlank()) statusMessage = message
                    if (!nextCertSha256.isNullOrBlank()) certSha256 = nextCertSha256
                }
            }

            override fun onClipboard(text: String) {
                scope.launch(Dispatchers.Main) {
                    val cm = context.getSystemService(ClipboardManager::class.java)
                    cm?.setPrimaryClip(ClipData.newPlainText("AeroTab Remote", text))
                }
            }
        }

        val reqW = viewportSize.width.coerceIn(640, 1920).toUShort()
        val reqH = viewportSize.height.coerceIn(480, 1200).toUShort()
        val opened = withContext(Dispatchers.IO) {
            runCatching {
                graph.core.openRemoteDesktop(
                    profileId = profileId,
                    passwordOverride = tempPassword.ifEmpty { null },
                    overrideIgnoreCert = overrideIgnoreCert,
                    width = reqW,
                    height = reqH,
                    callback = cb,
                    hostKeyCb = null,
                )
            }
        }
        opened
            .onSuccess { session = it }
            .onFailure { err ->
                stage = "error"
                statusMessage = err.message ?: "Connection failed"
            }
    }

    DisposableEffect(Unit) {
        onDispose {
            session?.disconnect()
            session = null
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text(
                            profile?.name ?: "Remote Desktop",
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            fontSize = 15.sp,
                        )
                        Text(
                            "${(profile?.kind ?: "remote").uppercase()} · ${fbW}×${fbH} · $stage",
                            fontSize = 11.sp,
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                },
                navigationIcon = {
                    IconButton(onClick = {
                        session?.disconnect()
                        onBack()
                    }) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
                actions = {
                    IconButton(onClick = {
                        zoom = 1f
                        pan = Offset.Zero
                    }) {
                        Icon(Icons.Default.FitScreen, contentDescription = "Reset Zoom")
                    }
                    IconButton(onClick = {
                        val clip = context.getSystemService(ClipboardManager::class.java)?.primaryClip
                        val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
                        if (!text.isNullOrEmpty()) {
                            session?.sendClipboard(text)
                        }
                    }) {
                        Icon(Icons.Default.ContentPaste, contentDescription = "Send Clipboard")
                    }
                    IconButton(onClick = { showKeyboardBar = !showKeyboardBar }) {
                        Icon(Icons.Default.Keyboard, contentDescription = "Keyboard")
                    }
                    IconButton(onClick = { connectNonce += 1 }) {
                        Icon(Icons.Default.Refresh, contentDescription = "Reconnect")
                    }
                },
            )
        },
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .imePadding()
                .background(Color(0xFF0B0E14)),
        ) {
            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .onSizeChanged { viewportSize = it }
                    .pointerInput(fbW, fbH, zoom, pan, session) {
                        detectTransformGestures { _, panChange, zoomChange, _ ->
                            val nextZoom = (zoom * zoomChange).coerceIn(1f, 4f)
                            zoom = nextZoom
                            pan = if (nextZoom <= 1.01f) Offset.Zero else pan + panChange
                        }
                    }
                    .pointerInput(fbW, fbH, zoom, pan, session) {
                        detectTapGestures(
                            onTap = { pos ->
                                val s = session ?: return@detectTapGestures
                                val (rx, ry) = mapTouchToRemote(pos) ?: return@detectTapGestures
                                s.sendPointer(rx.toUShort(), ry.toUShort(), 1u, 0, 0)
                                s.sendPointer(rx.toUShort(), ry.toUShort(), 0u, 0, 0)
                            },
                            onDoubleTap = { pos ->
                                val s = session ?: return@detectTapGestures
                                val (rx, ry) = mapTouchToRemote(pos) ?: return@detectTapGestures
                                repeat(2) {
                                    s.sendPointer(rx.toUShort(), ry.toUShort(), 1u, 0, 0)
                                    s.sendPointer(rx.toUShort(), ry.toUShort(), 0u, 0, 0)
                                }
                            },
                            onLongPress = { pos ->
                                val s = session ?: return@detectTapGestures
                                val (rx, ry) = mapTouchToRemote(pos) ?: return@detectTapGestures
                                // Right-click
                                s.sendPointer(rx.toUShort(), ry.toUShort(), 4u, 0, 0)
                                s.sendPointer(rx.toUShort(), ry.toUShort(), 0u, 0, 0)
                            },
                        )
                    },
            ) {
                Canvas(modifier = Modifier.fillMaxSize()) {
                    @Suppress("UNUSED_VARIABLE")
                    val rev = frameRev
                    val bmp = fb.snapshot()
                    val vw = size.width
                    val vh = size.height
                    if (vw > 0f && vh > 0f && bmp.width > 0 && bmp.height > 0) {
                        val baseScale = min(vw / bmp.width.toFloat(), vh / bmp.height.toFloat())
                        val drawW = (bmp.width * baseScale * zoom).roundToInt().coerceAtLeast(1)
                        val drawH = (bmp.height * baseScale * zoom).roundToInt().coerceAtLeast(1)
                        val left = ((vw - drawW) / 2f + pan.x).roundToInt()
                        val top = ((vh - drawH) / 2f + pan.y).roundToInt()
                        drawImage(
                            image = bmp.asImageBitmap(),
                            dstOffset = IntOffset(left, top),
                            dstSize = IntSize(drawW, drawH),
                        )
                    }
                }

                if (stage == "connecting" || stage == "tcp_connect" || stage == "tls_handshake" || stage == "auth") {
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = 0.92f),
                        modifier = Modifier.align(Alignment.Center),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                        ) {
                            CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                            Spacer(Modifier.width(10.dp))
                            Text("Connecting (${stage})...", fontSize = 13.sp)
                        }
                    }
                } else if (stage == "error" || stage == "disconnected") {
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = MaterialTheme.colorScheme.surfaceContainerHigh,
                        modifier = Modifier
                            .align(Alignment.Center)
                            .padding(20.dp)
                            .fillMaxWidth(),
                    ) {
                        Column(
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                            modifier = Modifier.padding(16.dp),
                        ) {
                            Text(
                                if (stage == "error") "Connection Failed" else "Session Disconnected",
                                style = MaterialTheme.typography.titleMedium,
                            )
                            statusMessage?.let {
                                Text(
                                    it,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            certSha256?.let { sha ->
                                Text(
                                    "SHA-256: $sha",
                                    fontFamily = FontFamily.Monospace,
                                    fontSize = 11.sp,
                                )
                            }
                            OutlinedTextField(
                                value = tempPassword,
                                onValueChange = { tempPassword = it },
                                label = { Text("Temporary password (optional)") },
                                visualTransformation = PasswordVisualTransformation(),
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Button(
                                    onClick = { connectNonce += 1 },
                                    modifier = Modifier.weight(1f),
                                ) { Text("Reconnect") }
                                if (certSha256 != null) {
                                    OutlinedButton(
                                        onClick = {
                                            overrideIgnoreCert = true
                                            connectNonce += 1
                                        },
                                        modifier = Modifier.weight(1f),
                                    ) { Text("Trust & Retry") }
                                }
                            }
                        }
                    }
                }
            }

            if (showKeyboardBar) {
                Surface(color = MaterialTheme.colorScheme.surfaceContainer) {
                    Column(
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 8.dp, vertical = 6.dp),
                    ) {
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
                        ) {
                            FilterChip(selected = false, onClick = { sendSpecialKey(0x01u, 0xff1bu) }, label = { Text("Esc") })
                            FilterChip(selected = false, onClick = { sendSpecialKey(0x0fu, 0xff09u) }, label = { Text("Tab") })
                            FilterChip(selected = false, onClick = { sendSpecialKey(0x1cu, 0xff0du) }, label = { Text("Enter") })
                            FilterChip(selected = false, onClick = { sendSpecialKey(0x0eu, 0xff08u) }, label = { Text("Bksp") })
                            FilterChip(selected = false, onClick = { session?.sendCtrlAltDel() }, label = { Text("Ctrl+Alt+Del") })
                        }
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            OutlinedTextField(
                                value = textInput,
                                onValueChange = { textInput = it },
                                placeholder = { Text("Type text to send...") },
                                singleLine = true,
                                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                                keyboardActions = KeyboardActions(onSend = {
                                    if (textInput.isNotEmpty()) {
                                        session?.sendUnicodeText(textInput)
                                        textInput = ""
                                    }
                                }),
                                modifier = Modifier.weight(1f),
                            )
                            IconButton(onClick = {
                                if (textInput.isNotEmpty()) {
                                    session?.sendUnicodeText(textInput)
                                    textInput = ""
                                }
                            }) {
                                Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "Send Text")
                            }
                        }
                    }
                }
            }
        }
    }
}

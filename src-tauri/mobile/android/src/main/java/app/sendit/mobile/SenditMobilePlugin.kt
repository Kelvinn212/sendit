package app.sendit.mobile

import android.app.Activity
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.wifi.WifiManager
import android.os.Build
import android.webkit.MimeTypeMap
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.activity.result.ActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.FileProvider
import androidx.documentfile.provider.DocumentFile
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.util.Locale
import java.util.zip.Deflater
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlin.concurrent.thread

class ReceivedFilesProvider : FileProvider()

@InvokeArg
class FilePathArgs {
    lateinit var path: String
}

@TauriPlugin
class SenditMobilePlugin(private val activity: Activity) : Plugin(activity) {
    private var observing = false

    override fun load(webView: WebView) {
        if (observing) return
        val owner = activity as? ComponentActivity ?: return
        val wifi = activity.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
        val multicast = wifi?.createMulticastLock("Sendit discovery")?.apply { setReferenceCounted(false) }
        val localNetwork = "android.permission.ACCESS_LOCAL_NETWORK"
        val access = if (Build.VERSION.SDK_INT >= 37 && activity.applicationInfo.targetSdkVersion >= 37) {
            owner.activityResultRegistry.register("sendit-local-network", ActivityResultContracts.RequestPermission()) { }
        } else null
        var permissionRequested = false
        owner.lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                if (multicast != null && !multicast.isHeld) multicast.acquire()
            }

            override fun onResume(owner: LifecycleOwner) {
                if (access != null && !permissionRequested &&
                    activity.checkSelfPermission(localNetwork) != PackageManager.PERMISSION_GRANTED
                ) {
                    permissionRequested = true
                    access.launch(localNetwork)
                }
            }

            override fun onStop(owner: LifecycleOwner) {
                if (multicast?.isHeld == true) multicast.release()
            }

            override fun onDestroy(owner: LifecycleOwner) {
                access?.unregister()
            }
        })
        observing = true
    }

    @Command
    fun shareFile(invoke: Invoke) {
        val file = File(invoke.parseArgs(FilePathArgs::class.java).path)
        activity.runOnUiThread {
            try {
                val uri = FileProvider.getUriForFile(activity, activity.packageName + ".sendit.received", file)
                val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase(Locale.ROOT))
                    ?: "application/octet-stream"
                val share = Intent(Intent.ACTION_SEND).apply {
                    type = mime
                    putExtra(Intent.EXTRA_STREAM, uri)
                    clipData = ClipData.newRawUri(file.name, uri)
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
                activity.startActivity(Intent.createChooser(share, null))
                invoke.resolve()
            } catch (error: Exception) {
                invoke.reject(error.message ?: "The received file could not be opened")
            }
        }
    }

    @Command
    fun packageFolder(invoke: Invoke) {
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        startActivityForResult(invoke, intent, "folderPicked")
    }

    @ActivityCallback
    fun folderPicked(invoke: Invoke, result: ActivityResult) {
        val uri = result.data?.data
        if (result.resultCode != Activity.RESULT_OK || uri == null) {
            invoke.resolve(JSObject())
            return
        }

        val archive = File(invoke.parseArgs(FilePathArgs::class.java).path)
        thread(name = "sendit-prepare-folder") {
            try {
                val tree = DocumentFile.fromTreeUri(activity, uri) ?: error("The folder could not be read")
                val name = archivePart(tree.name)
                ZipOutputStream(archive.outputStream().buffered()).use { zip ->
                    zip.setLevel(Deflater.NO_COMPRESSION)
                    appendFolder(zip, tree, name, 0)
                }
                invoke.resolve(JSObject().apply { put("name", "${name.take(60)}.zip") })
            } catch (error: Exception) {
                archive.delete()
                invoke.reject(error.message ?: "The folder could not be prepared")
            }
        }
    }

    private fun appendFolder(zip: ZipOutputStream, folder: DocumentFile, path: String, depth: Int) {
        require(depth < 48) { "The selected folder is too deeply nested" }
        zip.putNextEntry(ZipEntry("$path/"))
        zip.closeEntry()

        val names = mutableSetOf<String>()
        for (child in folder.listFiles()) {
            val base = archivePart(child.name)
            var name = base
            var copy = 1
            while (!names.add(name)) {
                name = "$copy-$base"
                copy++
            }
            val childPath = "$path/$name"
            if (child.isDirectory) {
                appendFolder(zip, child, childPath, depth + 1)
            } else if (child.isFile) {
                zip.putNextEntry(ZipEntry(childPath))
                val input = activity.contentResolver.openInputStream(child.uri) ?: error("Unable to read $name")
                input.use { it.copyTo(zip, 64 * 1024) }
                zip.closeEntry()
            }
        }
    }

    private fun archivePart(name: String?): String {
        val safe = name.orEmpty().map { character ->
            if (character.isISOControl() || character in "/\\:*?\"<>|") '_' else character
        }.joinToString("").trimEnd('.', ' ')
        return safe.ifBlank { "Folder" }
    }
}

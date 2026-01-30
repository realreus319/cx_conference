package ai.chaoxi.conference.util

import java.awt.GraphicsEnvironment
import java.awt.Rectangle
import java.awt.Robot
import java.awt.image.BufferedImage
import java.io.ByteArrayOutputStream
import javax.imageio.ImageIO

object ScreenUtil {
    private val TAG = "Cx.ScreenUtil"
    fun captureScreen(): BufferedImage {
        val ge = GraphicsEnvironment.getLocalGraphicsEnvironment()
        val screens = ge.screenDevices
        val defaultScreen = ge.defaultScreenDevice

//        log.info { "共检测到 ${screens.size} 个屏幕：" }

        screens.forEachIndexed { index, screen ->
            val config = screen.defaultConfiguration
            val bounds = config.bounds
            val isPrimary = screen == defaultScreen

//            log.info {
//                """
//            屏幕 $index:
//              ID: ${screen.iDstring}
//              分辨率: ${bounds.width}x${bounds.height}
//              位置: (${bounds.x}, ${bounds.y})
//              是否主屏幕: $isPrimary
//            """.trimIndent()
//            }
        }
        val targetScreen = screens.firstOrNull { it != defaultScreen } ?: defaultScreen
        val bounds = targetScreen.defaultConfiguration.bounds

        val robot = Robot(targetScreen)
        return robot.createScreenCapture(bounds)
    }


    fun captureScreenToByteArray(): ByteArray {
        val ge = GraphicsEnvironment.getLocalGraphicsEnvironment()
        val screens = ge.screenDevices
        val screen = if (screens.size > 1) screens.last() else screens[0]
        val bounds: Rectangle = screen.defaultConfiguration.bounds

        val robot = Robot(screen)
        val bufferedImage: BufferedImage = robot.createScreenCapture(bounds)

        val output = ByteArrayOutputStream()
        ImageIO.write(bufferedImage, "jpg", output)
        return output.toByteArray()
    }

}
#![allow(non_snake_case)]

/*
 * webworker，用于处理图片数据，并返回处理结果。
 * 修改后要手动编译一下放到public,执行下列命令
 * npx tsc src/utils/presentationUtil/imageCapture/ImageWorker.ts --outDir public/js --target ESNext --module ESNext --lib ES2020 --lib DOM --removeComments true
 * */

use crate::dto::ImageWorkerCompareOutput;
use crate::log;
use fast_image_resize as fir;
use fast_image_resize::images::Image;
use jpeg_encoder::{ColorType, Encoder};
use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone)]
pub struct Frame {
    pub rgba: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub is_extended: bool,
}

pub struct ImageWorker {
    frameQueue: Vec<Arc<Vec<u8>>>,
    prevSlide: Option<Arc<Vec<u8>>>,
    prevImage: bool,
    dynamicCount: i32,
    isTempImageSend: bool,
    stableCount: i32,
    currentGrid: Option<Vec<Vec<i32>>>,
    cachedWidth: usize,
    cachedHeight: usize,
    lastResizeMs: u128,
    lastEncodeMs: u128,
}

const THRESHOLD: f64 = 0.97;
const SLIDE_THRESHOLD: f64 = 0.9;
const MAX_QUEUE_SIZE: usize = 4;

impl ImageWorker {
    pub fn new() -> Self {
        Self {
            frameQueue: Vec::new(),
            prevSlide: None,
            prevImage: false,
            dynamicCount: 0,
            isTempImageSend: false,
            stableCount: 0,
            currentGrid: None,
            cachedWidth: 0,
            cachedHeight: 0,
            lastResizeMs: 0,
            lastEncodeMs: 0,
        }
    }

    pub fn clear(&mut self) {
        self.frameQueue.clear();
        self.prevSlide = None;
        self.prevImage = false;
        self.dynamicCount = 0;
        self.isTempImageSend = false;
        self.stableCount = 0;
        self.currentGrid = None;
        self.lastResizeMs = 0;
        self.lastEncodeMs = 0;
    }

    pub fn last_resize_ms(&self) -> u128 {
        self.lastResizeMs
    }

    pub fn last_encode_ms(&self) -> u128 {
        self.lastEncodeMs
    }

    /** 判断画面是否静止超过1.5秒，判断成功返回bitmap，否则为null  */
    pub fn compareImages(
        &mut self,
        frame: Frame,
        isExtended: bool,
    ) -> Result<Option<ImageWorkerCompareOutput>, Box<dyn Error + Send + Sync>> {
        let startTime = Instant::now(); // 记录开始时间
        let scaled = self.toIntArray(frame)?;
        self.lastResizeMs = scaled.resize_ms;

        //onFrame(pixels)
        self.frameQueue.push(scaled.pixels.clone());
        if self.frameQueue.len() > MAX_QUEUE_SIZE {
            self.frameQueue.remove(0);
        }
        log::debug(&format!("图来了 {:?}", startTime));
        // 如果是第一次添加图片，直接添加不去比较
        if !self.prevImage {
            self.prevImage = true;
            self.prevSlide = Some(scaled.pixels.clone());
            let (blob, encode_ms) = self.getBlob(&scaled.rgb, scaled.width, scaled.height)?;
            self.lastEncodeMs = encode_ms;
            let spentTime = startTime.elapsed().as_millis();
            return Ok(Some(ImageWorkerCompareOutput {
                blob,
                score: 1.0,
                spent_time: spentTime,
                width: scaled.width,
                height: scaled.height,
                grid: None,
                is_extended: Some(isExtended),
            }));
        }

        if self.frameQueue.len() < MAX_QUEUE_SIZE {
            return Ok(None);
        }
        // 与队首第一张比较
        let pixelScore = self.calculateSimilarity(
            self.frameQueue[0].as_slice(),
            scaled.pixels.as_slice(),
            THRESHOLD,
        );
        let isPixelDiff = pixelScore <= THRESHOLD;
        // const textSore = calculateScreenTextSimilarity(frameQueue[2], pixels);
        // const isTextDiff = textSore <= 0.7;
        // const isDiff = isPixelDiff || isTextDiff;

        self.prevImage = true;

        // 画面是不是还在动
        if isPixelDiff {
            log::debug(&format!("变化  ${isPixelDiff}"));
            self.dynamicCount += 1;
            self.stableCount = 0; // ⭐ 一旦不稳定，稳定计数清零
            self.currentGrid = None;
            // 画面不稳定5秒种只添加一张临时图片
            if self.dynamicCount >= 10 && !self.isTempImageSend {
                self.isTempImageSend = true;
                let (blob, encode_ms) = self.getBlob(&scaled.rgb, scaled.width, scaled.height)?;
                self.lastEncodeMs = encode_ms;
                let spentTime = startTime.elapsed().as_millis();
                return Ok(Some(ImageWorkerCompareOutput {
                    blob,
                    score: pixelScore,
                    spent_time: spentTime,
                    width: scaled.width,
                    height: scaled.height,
                    grid: None,
                    is_extended: Some(isExtended),
                }));
            }
            return Ok(None);
        } else {
            if self.prevSlide.is_none() {
                return Ok(None);
            }
            self.stableCount += 1;
            // “画面停下来后，是不是换了一页”
            /* 对比上一张slide图像对比，这个判断条件是为了解决循环播放的动画重复录入的问题 */
            let prevSlidePixels = self.prevSlide.as_ref().unwrap();
            let isPrevSlidePixelDiff =
                self.calculateSimilarity(
                    prevSlidePixels.as_slice(),
                    scaled.pixels.as_slice(),
                    SLIDE_THRESHOLD,
                )
                    <= SLIDE_THRESHOLD;
            let textResult = self.calculateScreenTextSimilarity(
                prevSlidePixels.as_slice(),
                scaled.pixels.as_slice(),
            );
            let isPrevSlideTextDiff = textResult.score < 0.7;
            // 检测到了文本变化，视为图片动了
            if isPrevSlideTextDiff {
                self.dynamicCount += 1;
                self.stableCount = 0; // ⭐ 一旦不稳定，稳定计数清零
                self.currentGrid = Some(textResult.grid.clone()); // 缓存文字识别结果
            }
            let isPrevSlideDiff = isPrevSlidePixelDiff || isPrevSlideTextDiff;
            log::debug(&format!(
                "没变化  像素{} text{} 组合{} dynamicCount:{} stableCount:{}",
                isPrevSlidePixelDiff,
                isPrevSlideTextDiff,
                isPrevSlideDiff,
                self.dynamicCount,
                self.stableCount
            ));
             // ⭐ 核心条件：稳定 3 次
            if self.dynamicCount > 0 && isPrevSlideDiff {
                self.prevSlide = Some(scaled.pixels.clone());
                self.dynamicCount = 0;
                self.isTempImageSend = false;
                let (blob, encode_ms) = self.getBlob(&scaled.rgb, scaled.width, scaled.height)?;
                self.lastEncodeMs = encode_ms;
                let spentTime = startTime.elapsed().as_millis();
                return Ok(Some(ImageWorkerCompareOutput {
                    blob,
                    score: pixelScore,
                    spent_time: spentTime,
                    width: scaled.width,
                    height: scaled.height,
                    grid: self.currentGrid.clone(),
                    is_extended: Some(isExtended),
                }));
            }
            return Ok(None);
        }
    }

    /** 横竖每隔8个像素采样对比 **/
    fn calculateSimilarity(&self, a: &[u8], b: &[u8], threshold: f64) -> f64 {
        let step = 8usize;
        let w = self.cachedWidth;
        let h = self.cachedHeight;
        let total = (w / step) * (h / step);
        let mut diff = 0usize;
        let maxDiff = (total as f64 * (1.0 - threshold)) as usize;

        for x in (0..w).step_by(step) {
            for y in (0..h).step_by(step) {
                let idx = (y * w + x) * 4; // RGBA
                if !self.isColorSimilar(
                    a[idx],
                    b[idx],
                    a[idx + 1],
                    b[idx + 1],
                    a[idx + 2],
                    b[idx + 2],
                ) {
                    diff += 1;
                    if diff >= maxDiff {
                        return (total - diff) as f64 / total as f64;
                    }
                }
            }
        }
        (total - diff) as f64 / total as f64
    }

    fn isColorSimilar(&self, r1: u8, r2: u8, g1: u8, g2: u8, b1: u8, b2: u8) -> bool {
        let t = 2i16;
        (r1 as i16 - r2 as i16).abs() < t
            && (g1 as i16 - g2 as i16).abs() < t
            && (b1 as i16 - b2 as i16).abs() < t
    }

    /** bitmap 转为 像素 Uint8ClampedArray **/
    fn toIntArray(&mut self, frame: Frame) -> Result<ScaledFrame, Box<dyn Error + Send + Sync>> {
        let originalWidth = frame.width as usize;
        let originalHeight = frame.height as usize;

        // 计算缩放比例（仅当短边大于 1080 时）
        let shortEdge = originalWidth.min(originalHeight);
        let scale = if shortEdge > 1080 {
            1080.0 / shortEdge as f32
        } else {
            1.0
        };

        let w = (originalWidth as f32 * scale).round() as usize;
        let h = (originalHeight as f32 * scale).round() as usize;

        // 若缓存尺寸不一致则重建 canvas
        if (self.cachedWidth != 0 && self.cachedHeight != 0)
            && (w != self.cachedWidth || h != self.cachedHeight)
        {
            self.clear();
        }
        self.cachedWidth = w;
        self.cachedHeight = h;

        let rgba = frame.rgba;
        let (pixels, resize_ms) = if w != originalWidth || h != originalHeight {
            let rgba = match Arc::try_unwrap(rgba) {
                Ok(vec) => vec,
                Err(shared) => shared.as_ref().clone(),
            };
            let src =
                Image::from_vec_u8(frame.width, frame.height, rgba, fir::PixelType::U8x4)?;
            let mut dst = Image::new(w as u32, h as u32, fir::PixelType::U8x4);
            let mut resizer = fir::Resizer::new();
            let options = fir::ResizeOptions::new()
                .resize_alg(fir::ResizeAlg::Interpolation(fir::FilterType::Bilinear));
            let t0 = Instant::now();
            resizer.resize(&src, &mut dst, Some(&options))?;
            let resize_ms = t0.elapsed().as_millis();
            (Arc::new(dst.buffer().to_vec()), resize_ms)
        } else {
            (rgba, 0)
        };

        let mut rgb = Vec::with_capacity(w * h * 3);
        let pixels_slice = pixels.as_slice();
        for i in (0..pixels_slice.len()).step_by(4) {
            rgb.push(pixels_slice[i]);
            rgb.push(pixels_slice[i + 1]);
            rgb.push(pixels_slice[i + 2]);
        }

        Ok(ScaledFrame {
            pixels,
            rgb,
            width: w as u32,
            height: h as u32,
            resize_ms,
        })
    }

    fn getBlob(
        &self,
        rgb: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(Vec<u8>, u128), Box<dyn Error + Send + Sync>> {
        let t0 = Instant::now();
        let mut out = Vec::new();
        let encoder = Encoder::new(&mut out, 90);
        encoder.encode(rgb, width as u16, height as u16, ColorType::Rgb)?;
        let encode_ms = t0.elapsed().as_millis();
        Ok((out, encode_ms))
    }

    /* =========================================================
     * 全屏文字结构变化检测
     * ---------------------------------------------------------
     * 1. RGB → 亮度
     * 2. 利用相邻像素亮度梯度检测“文字边缘”
     * 3. 将边缘按横 / 竖方向分桶统计
     * 4. 对比两帧的结构分布
     * ========================================================= */

    /** 转化为亮度值 **/
    fn luminance(&self, r: u8, g: u8, b: u8) -> f64 {
        0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64
    }

    /**
     * 判断两个相邻像素之间，亮度变化是否“足够大”
     * 边缘阈值 18
     */
    fn isTextEdge(&self, y1: f64, y2: f64, threshold: f64) -> bool {
        // 阈值要明显大于视频编码噪声
        (y1 - y2).abs() > threshold
    }

    fn buildTextFingerprint(
        &self,
        data: &[u8],
        width: usize,
        height: usize,
        step: usize,
        bucketX: usize,
        bucketY: usize,
        hasGrid: bool,
    ) -> TextFeatureWithGrid {
        let mut hBins = vec![0; bucketY];
        let mut vBins = vec![0; bucketX];
        let mut grid = if hasGrid {
            Some(vec![vec![0; bucketX]; bucketY])
        } else {
            None
        };

        for y in (0..height).step_by(step) {
            for x in (1..width).step_by(step) {
                let idx1 = (y * width + x) * 4;
                let idx0 = (y * width + x - 1) * 4;

                let y1 = self.luminance(data[idx1], data[idx1 + 1], data[idx1 + 2]);
                let y0 = self.luminance(data[idx0], data[idx0 + 1], data[idx0 + 2]);

                if !self.isTextEdge(y1, y0, 18.0) {
                    continue;
                }

                let bx = ((x as f64 / width as f64) * bucketX as f64)
                    .floor()
                    .min((bucketX - 1) as f64) as usize;
                let by = ((y as f64 / height as f64) * bucketY as f64)
                    .floor()
                    .min((bucketY - 1) as f64) as usize;

                hBins[by] += 1;
                vBins[bx] += 1;

                if let Some(ref mut grid) = grid {
                    grid[by][bx] += 1;
                }
            }
        }

        TextFeatureWithGrid { hBins, vBins, grid }
    }

    /* 对比分桶  */
    fn compareBins(&self, a: &[i32], b: &[i32]) -> f64 {
        let mut diff = 0i32;
        let mut total = 0i32;

        for i in 0..a.len() {
            diff += (a[i] - b[i]).abs();
            total += a[i].max(b[i]);
        }

        // 两帧都没有文字边缘，认为完全相同
        if total == 0 {
            return 1.0;
        }

        1.0 - diff as f64 / total as f64
    }

    /* 文字边缘识别算法 */
    fn calculateScreenTextSimilarity(&self, prev: &[u8], curr: &[u8]) -> TextSimilarityResult {
        let width = self.cachedWidth;
        let height = self.cachedHeight;
        let step = 2usize;
        let bucketX = 32usize;
        let bucketY = 18usize;

        let fpA = self.buildTextFingerprint(prev, width, height, step, bucketX, bucketY, false);
        let fpB = self.buildTextFingerprint(curr, width, height, step, bucketX, bucketY, true);

        let hScore = self.compareBins(&fpA.hBins, &fpB.hBins);
        let vScore = self.compareBins(&fpA.vBins, &fpB.vBins);

        let score = (hScore + vScore) / 2.0;
        // 控制台打印文字识别点阵
        // if (score < 0.7 && fpB.grid) {
        //   console.log(`[TEXT] similarity=${score.toFixed(3)} ↓`);
        //   printGrid(fpB.grid);
        // }
        TextSimilarityResult {
            score,
            grid: fpB.grid.unwrap_or_default(),
        }
    }

    /** 打印带点帧 **/
    #[allow(dead_code)]
    fn printGrid(&self, grid: &[Vec<i32>], thresholdRatio: f64) {
        let h = grid.len();
        let w = grid[0].len();

        let mut max = 0;
        for row in grid {
            for v in row {
                if *v > max {
                    max = *v;
                }
            }
        }

        let mut out = String::from("\n");
        for y in 0..h {
            for x in 0..w {
                if (grid[y][x] as f64) > max as f64 * thresholdRatio {
                    out.push('●');
                } else {
                    out.push('·');
                    out.push(' ');
                }
            }
            out.push('\n');
        }
        log::info(&out);
    }

    /** 打印带强度点阵 **/
    #[allow(dead_code)]
    fn printGridNumber(&self, grid: &[Vec<i32>], thresholdRatio: f64) {
        let h = grid.len();
        let w = grid[0].len();

        let mut max = 0;
        for row in grid {
            for v in row {
                if *v > max {
                    max = *v;
                }
            }
        }

        let mut out = String::from("\n");
        for y in 0..h {
            for x in 0..w {
                let v = grid[y][x];
                if (v as f64) > max as f64 * thresholdRatio {
                    // 强度映射到 1-9
                    let level = ((v as f64 / max as f64) * 9.0).round().max(1.0) as i32;
                    out.push_str(&format!("{level} "));
                } else {
                    out.push('·');
                    out.push(' ');
                }
            }
            out.push('\n');
        }
        log::info(&out);
    }
}

/**
 * 文本特征
 * |====|====|====|====|  ← hBins[0]
 * |====|====|====|====|
 * |====|====|====|====|
 * 每一条横带统计：
 * “这一带里有多少像文字的边缘”
 * 有文字的行 → 数值高
 * 纯背景 → 接近 0
 * 判断 文字行是否变化 / 移动 / 增减
 *
 * vBins（Vertical Bins）
 * ||||  ||||  ||||
 * ||||  ||||  ||||
 * 每一条竖带统计：
 * “这一列里有多少像文字的边缘”
 * 判断 文字列结构是否变化（比如段落变宽、换行、标题消失）
 */
#[allow(dead_code)]
struct TextFeature {
    hBins: Vec<i32>,
    vBins: Vec<i32>,
}

/** 加入特征二维数组字段 **/
struct TextFeatureWithGrid {
    hBins: Vec<i32>, // 横向文字分布
    vBins: Vec<i32>, // 纵向文字分布
    grid: Option<Vec<Vec<i32>>>, // bucket x bucket
}

struct ScaledFrame {
    pixels: Arc<Vec<u8>>,
    rgb: Vec<u8>,
    width: u32,
    height: u32,
    resize_ms: u128,
}

struct TextSimilarityResult {
    score: f64,
    grid: Vec<Vec<i32>>,
}

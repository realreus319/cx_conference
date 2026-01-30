/*
 * webworker，用于处理图片数据，并返回处理结果。
 * 修改后要手动编译一下放到public,执行下列命令
 * npx tsc src/utils/presentationUtil/imageCapture/ImageWorker.ts --outDir public/js --target ESNext --module ESNext --lib ES2020 --lib DOM --removeComments true
 * */

import { ImageWorkerCompareOutput } from './Dto';

let frameQueue: Uint8ClampedArray[] = [];
let prevSlide: Uint8ClampedArray | null = null;
let prevImage: ImageBitmap | null = null;
let dynamicCount = 0;
let isTempImageSend = false;

let offscreenCanvas: OffscreenCanvas | null = null;
let offscreenCtx: OffscreenCanvasRenderingContext2D | null = null;
let cachedWidth = 0;
let cachedHeight = 0;

const threshold = 0.97;
const slideThreshold = 0.9;
const maxQueueSize = 4;

let stableCount = 0; // 连续被判定为“稳定”的次数
let currentGrid: number[][] | null = null  // 文字检测的二维数组


function startTimer(delayMs = 5 * 60 * 1000) {
  return setTimeout(() => {
    self.postMessage({ type: 'asr-timeout', time: Date.now() });
  }, delayMs);
}

let timerId = startTimer();

self.onmessage = async (event) => {
  const { type, data } = event.data;

  switch (type) {
    case 'compare': {
      const bitmap = data.imageBitmap as ImageBitmap;
      const isExtended = data.isExtended as boolean;
      const result = await compareImages(bitmap);
      if (result) {
        self.postMessage({ type: 'image-added', data: {
            ...result,
            isExtended: isExtended
          }});
      }
      break;
    }

    case 'clear': {
      frameQueue = [];
      prevSlide = null;
      prevImage = null;
      dynamicCount = 0;
      isTempImageSend = false;
      stableCount = 0;
      currentGrid = null;
      break;
    }

    case 'clearAsrTimer': {
      clearTimeout(timerId);
      timerId = startTimer();
      break;
    }
  }
};


/** 判断画面是否静止超过1.5秒，判断成功返回bitmap，否则为null  */
async function compareImages(img: ImageBitmap): Promise<ImageWorkerCompareOutput | null> {
  const startTime = performance.now(); // 记录开始时间
  const pixels = await toIntArray(img);
  //onFrame(pixels)
  frameQueue.push(pixels);
  if (frameQueue.length > maxQueueSize) frameQueue.shift();
  // 如果是第一次添加图片，直接添加不去比较
  if (!prevImage) {
    prevImage = img;
    prevSlide = pixels;
    const blob = await getBlob();
    const spentTime = Math.round(performance.now() - startTime);
    return { blob, score: 1, spentTime, width: img.width, height: img.height };
  }

  if (frameQueue.length < maxQueueSize) return null;
  // 与队首第一张比较
  const pixelScore = calculateSimilarity(frameQueue[0], pixels, threshold);
  const isPixelDiff = pixelScore <= threshold;
  // const textSore = calculateScreenTextSimilarity(frameQueue[2], pixels);
  // const isTextDiff = textSore <= 0.7;
  // const isDiff = isPixelDiff || isTextDiff;

  prevImage = img;

  // 画面是不是还在动
  if (isPixelDiff) {
    //console.log(`变化  ${isPixelDiff}`);
    dynamicCount++;
    stableCount = 0; // ⭐ 一旦不稳定，稳定计数清零
    currentGrid = null;
    // 画面不稳定5秒种只添加一张临时图片
    if (dynamicCount >= 10 && !isTempImageSend) {
      isTempImageSend = true;
      const blob = await getBlob();
      const spentTime = Math.round(performance.now() - startTime);
      return { blob, score: pixelScore, spentTime, width: img.width, height: img.height };
    }
    return null;
  } else {
    if(!prevSlide) return null;
    stableCount++;
    // “画面停下来后，是不是换了一页”
    /** 对比上一张slide图像对比，这个判断条件是为了解决循环播放的动画重复录入的问题 **/
    const isPrevSlidePixelDiff = calculateSimilarity(prevSlide, pixels, slideThreshold) <= slideThreshold;
    const textResult = calculateScreenTextSimilarity(prevSlide, pixels);
    const isPrevSlideTextDiff = textResult.score < 0.7;
    // 检测到了文本变化，视为图片动了
    if (isPrevSlideTextDiff){
      dynamicCount++;
      stableCount = 0; // ⭐ 一旦不稳定，稳定计数清零
      currentGrid = textResult.grid; // 缓存文字识别结果
    }
    const isPrevSlideDiff =  isPrevSlidePixelDiff || isPrevSlideTextDiff;
    // console.log(`没变化  像素${isPrevSlidePixelDiff} text${isPrevSlideDiff} 组合${isPrevSlideDiff} dynamicCount:${dynamicCount} stableCount:${stableCount}`);
    // ⭐ 核心条件：稳定 3 次
    if (dynamicCount > 0 && isPrevSlideDiff) {
      prevSlide = pixels;
      dynamicCount = 0;
      isTempImageSend = false;
      const blob = await getBlob();
      const spentTime = Math.round(performance.now() - startTime);
      return { blob, score: pixelScore, spentTime, width: img.width, height: img.height,grid:currentGrid };
    }
    return null;
  }
}

/** 横竖每隔8个像素采样对比 **/
function calculateSimilarity(a: Uint8ClampedArray, b: Uint8ClampedArray, threshold: number): number {
  const step = 8;
  const w = cachedWidth;
  const h = cachedHeight;
  const total = Math.floor(w / step) * Math.floor(h / step);
  let diff = 0;
  const maxDiff = total * (1 - threshold);

  for (let x = 0; x < w; x += step) {
    for (let y = 0; y < h; y += step) {
      const idx = (y * w + x) * 4; // RGBA
      if (!isColorSimilar(a[idx], b[idx], a[idx + 1], b[idx + 1], a[idx + 2], b[idx + 2])) {
        diff++;
        if (diff >= maxDiff) return (total - diff) / total;
      }
    }
  }
  return (total - diff) / total;
}


function isColorSimilar(r1: number, r2: number, g1: number, g2: number, b1: number, b2: number): boolean {
  const t = 2;
  return Math.abs(r1 - r2) < t && Math.abs(g1 - g2) < t && Math.abs(b1 - b2) < t;
}

/** bitmap 转为 像素 Uint8ClampedArray **/
async function toIntArray(bitmap: ImageBitmap): Promise<Uint8ClampedArray> {
  const originalWidth = bitmap.width;
  const originalHeight = bitmap.height;

  // 计算缩放比例（仅当短边大于 1080 时）
  const shortEdge = Math.min(originalWidth, originalHeight);
  const scale = shortEdge > 1080 ? 1080 / shortEdge : 1;

  const w = Math.round(originalWidth * scale);
  const h = Math.round(originalHeight * scale);

  // 若缓存尺寸不一致则重建 canvas
  if (!offscreenCanvas || !offscreenCtx || w !== cachedWidth || h !== cachedHeight) {
    offscreenCanvas = new OffscreenCanvas(w, h);
    offscreenCtx = offscreenCanvas.getContext('2d', { willReadFrequently: true })!;
    cachedWidth = w;
    cachedHeight = h;
  }

  offscreenCtx.drawImage(bitmap, 0, 0, w, h);
  const imageData = offscreenCtx.getImageData(0, 0, w, h);
  return imageData.data;
}

async function getBlob(): Promise<Blob> {
  return await offscreenCanvas!.convertToBlob({ type: 'image/jpeg', quality: 0.9 });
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
function luminance(r: number, g: number, b: number): number {
  return 0.299 * r + 0.587 * g + 0.114 * b;
}

/**
 * 判断两个相邻像素之间，亮度变化是否“足够大”
 * 边缘阈值 18
 */
function isTextEdge(y1: number, y2: number, threshold = 18): boolean {
  // 阈值要明显大于视频编码噪声
  return Math.abs(y1 - y2) > threshold;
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
interface TextFeature {
  hBins: number[]; // 横向文字分布
  vBins: number[]; // 纵向文字分布
}

/** 加入特征二维数组字段 **/
interface TextFeatureWithGrid extends TextFeature {
  grid?: number[][]; // bucket x bucket
}

function buildTextFingerprint(
  data: Uint8ClampedArray,
  width: number,
  height: number,
  step = 2,
  bucketX = 32,
  bucketY = 18,
  hasGrid: boolean = false,
): TextFeatureWithGrid {
  const hBins = new Array(bucketY).fill(0); // 横向投影（行）
  const vBins = new Array(bucketX).fill(0); // 纵向投影（列）

  const grid = hasGrid ? Array.from({ length: bucketY }, () => new Array(bucketX).fill(0))
    : undefined;

  for (let y = 0; y < height; y += step) {
    for (let x = 1; x < width; x += step) {
      const idx1 = (y * width + x) * 4;
      const idx0 = (y * width + x - 1) * 4;

      const y1 = luminance(
        data[idx1],
        data[idx1 + 1],
        data[idx1 + 2]
      );
      const y0 = luminance(
        data[idx0],
        data[idx0 + 1],
        data[idx0 + 2]
      );

      if (!isTextEdge(y1, y0)) continue;

      const bx = Math.min(
        bucketX - 1,
        Math.floor((x / width) * bucketX)
      );
      const by = Math.min(
        bucketY - 1,
        Math.floor((y / height) * bucketY)
      );

      hBins[by]++;
      vBins[bx]++;

      if (grid) {
        grid[by][bx]++;
      }
    }
  }
  return { hBins, vBins, grid };
}

/* 对比分桶  */
function compareBins(a: number[], b: number[]): number {
  let diff = 0;
  let total = 0;

  for (let i = 0; i < a.length; i++) {
    diff += Math.abs(a[i] - b[i]);
    total += Math.max(a[i], b[i]);
  }

  // 两帧都没有文字边缘，认为完全相同
  if (total === 0) return 1;

  return 1 - diff / total;
}

/* 文字边缘识别算法 */
function calculateScreenTextSimilarity(
  prev: Uint8ClampedArray,
  curr: Uint8ClampedArray,
): { score: number; grid: number[][]} {
  const width = cachedWidth;
  const height = cachedHeight;
  const step = 2;
  const bucketX = 32;
  const bucketY = 18;

  const fpA = buildTextFingerprint(prev, width, height, step, bucketX,bucketY);
  const fpB = buildTextFingerprint(curr, width, height, step, bucketX,bucketY, true);

  const hScore = compareBins(fpA.hBins, fpB.hBins);
  const vScore = compareBins(fpA.vBins, fpB.vBins);

  const score = (hScore + vScore) / 2;
  // 控制台打印文字识别点阵
  // if (score < 0.7 && fpB.grid) {
  //   console.log(`[TEXT] similarity=${score.toFixed(3)} ↓`);
  //   printGrid(fpB.grid);
  // }
  return { score: score, grid:fpB.grid!!}
}

/** 打印带点帧 **/
function printGrid(grid: number[][], thresholdRatio = 0.15) {
  const h = grid.length;
  const w = grid[0].length;

  let max = 0;
  for (const row of grid) {
    for (const v of row) max = Math.max(max, v);
  }

  let out = '\n';
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      out += grid[y][x] > max * thresholdRatio ? '● ' : '· ';
    }
    out += '\n';
  }
  console.log(out);
}

/** 打印带强度点阵 **/
function printGridNumber(
  grid: number[][],
  thresholdRatio = 0.15
) {
  const h = grid.length;
  const w = grid[0].length;

  let max = 0;
  for (const row of grid) {
    for (const v of row) max = Math.max(max, v);
  }

  let out = '\n';
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const v = grid[y][x];
      if (v > max * thresholdRatio) {
        // 强度映射到 1–9
        const level = Math.max(
          1,
          Math.round((v / max) * 9)
        );
        out += level + ' ';
      } else {
        out += '· ';
      }
    }
    out += '\n';
  }
  console.log(out);
}

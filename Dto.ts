import { PresentationSlideItem } from '@/models/Presentation.model';

export interface ImageWorkerCompareOutput {
  score: number;
  blob: Blob;
  spentTime: number;
  width:number;
  height:number;
  grid?: number[][] | null;
  isExtended?: boolean;

}

export interface SlideCompareMetaData {
  score: number;
  base64: string;
  spentTime: number;
  width:number;
  height:number;
  grid?: number[][] | null
  isExtended: boolean;
  SlideItem: PresentationSlideItem|null;
}

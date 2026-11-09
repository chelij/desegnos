import type { Project } from '../types';
import { snapValue, type Point } from './camera';

/** Percent grid lines divide the active boundary on each axis; pixels use the canvas origin. */
export function canvasGrid(project: Project, sizeId?: string | null) {
  const size = project.pages.flatMap(page => page.sizes).find(size => size.id === sizeId)
    ?? project.pages.find(page => page.id === project.homePageId)?.sizes[0] ?? project.pages[0]?.sizes[0];
  const spacing = project.gridSettings.spacing;
  return project.gridSettings.unit === 'percent' && size
    ? { x: size.width * spacing / 100, y: size.height * spacing / 100, origin: { x: size.x, y: size.y } }
    : { x: spacing, y: spacing, origin: { x: 0, y: 0 } };
}

export function snapCanvasPoint(project: Project, point: Point, sizeId?: string | null): Point {
  if (!project.gridSettings.snap) return point;
  const grid = canvasGrid(project, sizeId);
  return { x: grid.origin.x + snapValue(point.x - grid.origin.x, grid.x), y: grid.origin.y + snapValue(point.y - grid.origin.y, grid.y) };
}

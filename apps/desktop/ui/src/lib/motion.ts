export const SPRING_SNAPPY = {
  type: "spring",
  stiffness: 420,
  damping: 32,
  mass: 0.8,
} as const;

export const SPRING_FLUID = {
  type: "spring",
  stiffness: 260,
  damping: 28,
  mass: 1.0,
} as const;

export const SPRING_GENTLE = {
  type: "spring",
  stiffness: 140,
  damping: 24,
  mass: 1.2,
} as const;

import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

// The kit build is vite.config.ts; tests must not run in its library mode.
export default defineConfig({ plugins: [react()] });

export type BinarySource = "explicit" | "env" | "config" | "install" | "path";
export interface ServerStatus {
  running: boolean;
  pid: number | null;
  host: string;
  port: number;
  binary: string;
  binary_source: BinarySource;
}
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { Compiler } from '@ray/compiler';

const runs = 5;
const benchmarks = ['sum', 'fib', 'strings'];

const timeBinary = (path: string): number => {
  const started = process.hrtime.bigint();
  const execution = spawnSync(path, [], { encoding: 'utf8' });

  if (execution.status !== 0) {
    throw new Error(`Benchmark failed: ${execution.stderr}`);
  }

  return Number(process.hrtime.bigint() - started) / 1e6;
};

const median = (values: number[]): number => {
  const sorted = [...values].sort((left, right) => left - right);
  return sorted[Math.floor(sorted.length / 2)] ?? 0;
};

for (const name of benchmarks) {
  const rayBinary = join(tmpdir(), `ray-benchmark-${name}`);
  const build = new Compiler().buildProject(
    `benchmarks/${name}.ray`,
    rayBinary
  );

  if (!build.succeeded) {
    console.error(build.compilation.formatDiagnostics());
    console.error(build.output);
    process.exit(1);
  }

  const cBinary = join(tmpdir(), `ray-benchmark-${name}-c`);
  const cCompilation = spawnSync(
    'clang',
    ['-O2', `benchmarks/${name}.c`, '-o', cBinary],
    { encoding: 'utf8' }
  );

  if (cCompilation.status !== 0) {
    console.error(cCompilation.stderr);
    process.exit(1);
  }

  const rayTimes: number[] = [];
  const cTimes: number[] = [];

  for (let index = 0; index < runs; index += 1) {
    rayTimes.push(timeBinary(rayBinary));
    cTimes.push(timeBinary(cBinary));
  }

  const rayMedian = median(rayTimes);
  const cMedian = median(cTimes);

  console.log(
    `${name.padEnd(8)} ray ${rayMedian.toFixed(1).padStart(7)} ms   c ${cMedian
      .toFixed(1)
      .padStart(6)} ms   ${(rayMedian / cMedian).toFixed(1)}x slower`
  );
}

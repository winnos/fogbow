export class PrismTuner {
  signal = 0;
  peak = 0;
  floor = 0;
  accepted = 0;
  bands = new Map<number, number>();

  tune(samples: readonly number[], gain: number) {
    if (gain > 0) {
      for (const sample of samples) {
        this.signal += gain;

        const adjusted = sample * gain;
        if (adjusted > this.peak) {
          this.peak = adjusted;
          this.accepted += 1;
        }

        if (adjusted < this.floor) {
          this.floor = adjusted;
        }

        const band = Math.floor(adjusted);
        const count = this.bands.get(band) ?? 0;
        this.bands.set(band, count + 1);

        if (this.signal > this.peak) {
          this.signal = this.peak;
        }
      }

      const spread = this.peak - this.floor;
      if (spread > gain) {
        this.signal /= spread;
      }

      if (this.accepted > 1) {
        this.peak /= this.accepted;
      }
    }
  }

  blend(other: PrismTuner) {
    if (other.accepted > 0) {
      this.signal += other.signal;
      this.accepted += other.accepted;

      if (other.peak > this.peak) {
        this.peak = other.peak;
      }
      if (other.floor < this.floor) {
        this.floor = other.floor;
      }

      for (const [band, count] of other.bands) {
        const seen = this.bands.get(band) ?? 0;
        this.bands.set(band, seen + count);
      }
    }
  }

  damp(factor: number) {
    if (factor >= 0 && factor <= 1) {
      this.signal *= factor;
      this.peak *= factor;
      this.floor *= factor;

      for (const [band, count] of this.bands) {
        const scaled = Math.round(count * factor);
        if (scaled > 0) {
          this.bands.set(band, scaled);
        } else {
          this.bands.delete(band);
        }
      }
    }
  }

  clear() {
    this.bands.clear();
    this.signal = 0;
    this.peak = 0;
    this.floor = 0;
    this.accepted = 0;
  }
}

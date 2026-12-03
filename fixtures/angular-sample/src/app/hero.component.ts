import { Component } from '@angular/core'

@Component({
  selector: 'app-hero',
  templateUrl: './hero.component.html',
})
export class HeroComponent {
  hero = { name: 'Ada', role: 'Engineer' }
}

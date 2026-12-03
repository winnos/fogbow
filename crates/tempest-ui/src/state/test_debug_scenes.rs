#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestDebugScene {
    InlineValues,
    SettingsDebugger,
    BrowserConfiguration,
    BrowserPaused,
    BrowserNotFound,
    MochaStack,
    PlaywrightProjects,
    CoverageGutter,
    CoverageWindow,
    CoverageEmpty,
    BrowserConfigurationTelex,
}

impl TestDebugScene {
    pub const ALL: [Self; 11] = [
        Self::InlineValues,
        Self::SettingsDebugger,
        Self::BrowserConfiguration,
        Self::BrowserPaused,
        Self::BrowserNotFound,
        Self::MochaStack,
        Self::PlaywrightProjects,
        Self::CoverageGutter,
        Self::CoverageWindow,
        Self::CoverageEmpty,
        Self::BrowserConfigurationTelex,
    ];

    pub fn fixture_files(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::InlineValues => &[(
                "pricing.js",
                "function price(subtotal, tax) {\n  const total = subtotal + tax;\n  return total;\n}\n\nprice(100, 8);\n",
            )],
            Self::BrowserPaused | Self::BrowserNotFound => &[(
                "src/main.ts",
                "function start(app: HTMLElement) {\n  const title = 'Checkout';\n  app.textContent = title;\n}\n\nstart(document.body);\n",
            )],
            Self::MochaStack => &[
                (
                    "test/pricing.test.js",
                    "describe('pricing', () => {\n  it('rounds fractional tax', () => {});\n});\n",
                ),
                (
                    "src/pricing.js",
                    "export function calculateTax(amount) {\n  return Math.round(amount * 0.08);\n}\n",
                ),
            ],
            Self::PlaywrightProjects => &[(
                "tests/checkout.spec.ts",
                "import { test } from '@playwright/test';\n\ntest('shows the order total', async ({ page }) => {\n  await page.goto('/checkout');\n});\n",
            )],
            _ => &[],
        }
    }
}

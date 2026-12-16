# Candles

*Charts and readings · from ctm-widgets*

A candlestick chart: each period's open, high, low and close, the volume
under the candles, the last price as a line across, and a crosshair whose
candle the top line reads out. Its source sends JSON: `candles` (every
candle, oldest first) or `candle` (one, the newest again or the next).
Up and down candles take the table's colour code (`"colours":
"red-up"` swaps them). imux's `candles` pane is this widget: [The
candles and ladder panes](../charts.md).


![a candlestick chart beside a depth ladder, filled by market.py](../img/charts.svg)

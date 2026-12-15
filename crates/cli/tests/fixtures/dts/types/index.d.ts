/** Old summary. */
declare namespace Shop {
	/** Buys things. */
	function Buy(player: Player, thing: string): boolean;
	const Version: string;
	function Gift(player: Player): void;
	interface Receipt {
		Item: string;
		Price: number;
	}
}
export = Shop;

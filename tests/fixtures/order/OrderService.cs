using System.Data;

namespace Shop
{
    public class OrderService : IOrderService
    {
        public void SaveOrder(DataTable rows)
        {
            var adapter = new OrdersTableAdapter();
            adapter.Update(rows);
        }
    }
}

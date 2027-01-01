using System.Data;
using System.ServiceModel;

namespace Shop
{
    public partial class OrderClient : ClientBase<IOrderService>, IOrderService
    {
        public void SaveOrder(DataTable rows)
        {
            base.Channel.SaveOrder(rows);
        }
    }
}

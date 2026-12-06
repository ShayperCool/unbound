using System.Diagnostics;
using System.Runtime.CompilerServices;
using Unbound.Box2D.Collision;
using Unbound.Box2D.Collision.Collider;
using Unbound.Box2D.Collision.Shapes;
using Unbound.Box2D.Common;

namespace Unbound.Box2D.Dynamics.Contacts
{
    internal class ChainAndPolygonContact : Contact
    {
        readonly EdgeShape edge = new EdgeShape();
        readonly PolygonShape segment = new PolygonShape();

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal override void Evaluate(ref Manifold manifold, in Transform xfA, Transform xfB)
        {
            var chain = (ChainShape)FixtureA.Shape;
            var poly = (PolygonShape)FixtureB.Shape;

            if (Unbound.Runtime.Physics2DWorld.MeasuredCastContacts
                && (chain.Radius > Settings.PolygonRadius || poly.Radius > Settings.PolygonRadius))
            {
                segment.SetSegment(chain.Vertices[ChildIndexA], chain.Vertices[ChildIndexA + 1], chain.Radius);
                CollisionUtils.CollidePolygons(ref manifold, segment, xfA, poly, xfB,
                    0.1f * Settings.LinearSlop, false, out _, rounded: true);
                return;
            }

            chain.GetChildEdge(edge, ChildIndexA);
            CollisionUtils.CollideEdgeAndPolygon(ref manifold, edge, xfA, poly, xfB);
        }
    }

    internal class ChainAndPolygonContactFactory : IContactFactory
    {
        private readonly ContactPool<ChainAndPolygonContact> _pool = new ContactPool<ChainAndPolygonContact>();

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public Contact Create(Fixture fixtureA, int indexA, Fixture fixtureB, int indexB)
        {
            Debug.Assert(fixtureA.ShapeType == ShapeType.Chain);
            Debug.Assert(fixtureB.ShapeType == ShapeType.Polygon);
            var contact = _pool.Get();
            contact.Initialize(fixtureA, indexA, fixtureB, indexB);
            return contact;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public void Destroy(Contact contact)
        {
            _pool.Return((ChainAndPolygonContact)contact);
        }
    }
}
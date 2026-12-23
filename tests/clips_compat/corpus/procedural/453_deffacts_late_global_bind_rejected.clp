;; Unlike a read, a seed's bind needs a defglobal that is already defined.
;; Level: boundary
;; Covers: deffacts, assertion-expression, defglobal, bind, source-order, compile-time-validation
(deffacts d (p (bind ?*late* 4)))
(defglobal ?*late* = 3)

; A deffacts cannot leave out a slot whose static default is a fact address.
(deftemplate item (slot n))
(defglobal ?*a* = (assert (item (n 1))))
(deftemplate pair (slot copy (default ?*a*)))
(deffacts seed (pair))

; A dynamic default, a supplied slot and an assertion of a rule are not affected.
(deftemplate item (slot n))
(defglobal ?*a* = (assert (item (n 1))))
(deftemplate pair (slot copy (default ?*a*)) (slot n))
(deftemplate dynamic (slot copy (default-dynamic ?*a*)))
(deffacts seed (pair (copy ?*a*) (n 1)) (pair (copy none) (n 2)) (dynamic))
(defrule r => (assert (pair (n 3))))

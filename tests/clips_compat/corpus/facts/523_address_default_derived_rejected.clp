; So does the dummy address derived for a FACT-ADDRESS slot.
(deftemplate item (slot n))
(defglobal ?*a* = (assert (item (n 1))))
(deftemplate pair (slot copy (type FACT-ADDRESS)) (slot n))
(deffacts seed (pair (n 2)))

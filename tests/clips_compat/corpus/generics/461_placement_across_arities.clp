;; A new method goes before the first one it outranks, whatever that method's
;; parameter count. With equal shared restrictions it outranks a method with
;; more parameters, and here that puts it before (?x STRING INTEGER) too.
;; Level: boundary
;; Covers: defmethod, method precedence
(defmethod g ((?x INTEGER STRING) ?y) two)
(defmethod g ((?x STRING INTEGER)) string-integer)
(defmethod g ((?x INTEGER STRING)) integer-string)
(defrule r => (printout t (g 1) " " (g 1 2) crlf))

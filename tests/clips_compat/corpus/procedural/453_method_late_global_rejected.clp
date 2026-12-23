;; Neither a method query nor its body can name a later defglobal.
;; Level: boundary
;; Covers: defmethod, method-query, defglobal, source-order, compile-time-validation
(defmethod over ((?x INTEGER (> ?x ?*late*))) TRUE)
(defmethod scaled ((?x INTEGER)) (* ?x ?*late*))
(defglobal ?*late* = 3)
